//! HIR: `require` functions made by node:module's `createRequire`, called with a built-in module's name.
//!
//! `const require = createRequire(import.meta.url); const fs = require("fs");` (any module, ES or CommonJS): a built-in
//! module needs no JavaScript loaded at run time — the call returns the same exports object a CommonJS `require("fs")`
//! returns (hir_cjs.rs `builtin_exports`), whatever file the require function was made for. Recognized when the callee
//! is an identifier declared `const x = createRequire(…)` (or `= m.createRequire(…)` through a namespace / default import
//! of node:module), where the checker resolves `createRequire` to node:module's export, and the one argument is a string
//! literal naming a built-in module. The binding is still read (its TDZ applies) and `createRequire` still ran when the
//! `const` was initialized (its argument checks). Any other call of such a function keeps the run-time path of
//! lib/node/module.ts (refused there: loading JavaScript at run time). mod.rs puts the named built-in modules in the
//! program (npm.rs `created_require_builtins`).
//!
//! `process.getBuiltinModule("lit")` (the receiver resolves to node:process's `process`, `lit` a built-in module with an
//! implementation): the same exports object, unless the program replaced `process.getBuiltinModule` — the method is read
//! once, compared with node:process's own function, and called as usual when it is another one. A built-in module
//! without an implementation in lib, or a name Node does not know, keeps the run-time path in both forms.
//!
//! `__tsn2_builtin_module(id)` (declared only by lib/node/process.ts, for a `process.getBuiltinModule` reached at run
//! time: `Reflect.apply(desc.value, process, [id])`): try available exports first, then recognize other built-ins — the
//! exports object when that module is compiled into the program, `null` for a built-in this program does not contain,
//! undefined for any other string.
use super::*;
use crate::nodelib;

impl Lower<'_> {
    /// Call hook: `r("lit")` of a created require function, `lit` a built-in module (see the module comment).
    pub(super) fn created_require_call(&mut self, n: P<Node>) -> Res<Option<EK>> {
        let c = n.as_call_expression();
        let args = c.arguments.nodes();
        if args.len() != 1 || !matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) || c.expression.kind() != Kind::Identifier || n.question_dot_token().is_some() {
            return Ok(None);
        }
        let spec = args[0].text().to_string();
        if !self.has_builtin_impl(&spec) || !self.is_created_require(c.expression)? {
            return Ok(None);
        }
        let callee = self.expr(c.expression)?;
        let obj = self.builtin_exports(n, &spec)?;
        Ok(Some(EK::Block(vec![HStmt::Expr(callee)], Box::new(HExpr { k: obj, ty: HTy::Other }))))
    }

    /// `spec` names a built-in module lib implements.
    fn has_builtin_impl(&self, spec: &str) -> bool {
        nodelib::builtin_name(spec).is_some() && matches!(self.node.module(spec), Some(Ok(_)))
    }

    /// Call hook: `process.getBuiltinModule("lit")` (see the module comment).
    pub(super) fn get_builtin_module_call(&mut self, n: P<Node>) -> Res<Option<EK>> {
        let c = n.as_call_expression();
        let args = c.arguments.nodes();
        let f = c.expression;
        if args.len() != 1 || !matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) || n.question_dot_token().is_some() || f.kind() != Kind::PropertyAccessExpression || f.question_dot_token().is_some() {
            return Ok(None);
        }
        let pa = f.as_property_access_expression();
        if pa.name.text() != "getBuiltinModule" || pa.expression.kind() != Kind::Identifier {
            return Ok(None);
        }
        let spec = args[0].text().to_string();
        if !self.has_builtin_impl(&spec) {
            return Ok(None);
        }
        let Some(Ok(pf)) = self.node.module("process") else { return Ok(None) };
        let (Some(pd), Some(gd)) = (self.node_export(pf, "default"), self.node_export(pf, "getBuiltinModule")) else { return Ok(None) };
        let recv = pa.expression;
        let Some(sym) = self.value_symbol(recv) else { return Ok(None) };
        let got = self.node_resolve(recv, sym)?;
        let want = self.node_decl_id(recv, pd)?;
        if got != Some(want) {
            return Ok(None);
        }
        let gid = self.node_decl_id(f, gd)?;
        if !self.module_funcs.contains(&gid) {
            return Ok(None);
        }
        let e = |k: EK| HExpr { k, ty: HTy::Other };
        let (pv, mv) = (self.tmp(n, "getBuiltinModule:recv"), self.tmp(n, "getBuiltinModule:method"));
        let r = self.expr(recv)?;
        let obj = self.builtin_exports(n, &spec)?;
        let call = EK::CallThis { f: Box::new(e(EK::Read(mv))), this: Box::new(e(EK::Read(pv))), args: vec![e(EK::Str(spec))] };
        let same = EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(mv))), Box::new(e(EK::FuncRef(gid))));
        Ok(Some(EK::Block(
            vec![HStmt::Let(pv, Some(r)), HStmt::Let(mv, Some(e(EK::Get(Box::new(e(EK::Read(pv))), Key::Name("getBuiltinModule".into())))))],
            Box::new(e(EK::Cond(Box::new(e(same)), Box::new(e(obj)), Box::new(e(call))))),
        )))
    }

    /// Call hook: lib's `__tsn2_builtin_module(id)` (see the module comment).
    pub(super) fn builtin_module_table_call(&mut self, n: P<Node>) -> Res<Option<EK>> {
        let c = n.as_call_expression();
        let f = c.expression;
        if f.kind() != Kind::Identifier || f.text() != "__tsn2_builtin_module" || c.arguments.nodes().len() != 1 {
            return Ok(None);
        }
        let Some(sym) = self.value_symbol(f) else { return Ok(None) };
        let Some(d) = sym.declarations().first().copied() else { return Ok(None) };
        if nodelib::native_name(d).is_none() || !tsrs_ast::get_source_file_of_node(d).is_some_and(nodelib::is_lib_file) {
            return Ok(None);
        }
        let e = |k: EK| HExpr { k, ty: HTy::Other };
        let t = self.tmp(n, "builtin-module:id");
        let arg = self.expr(c.arguments.nodes()[0])?;
        let mut linked = Vec::new();
        let mut missing = String::new();
        let mut longest = 0;
        for &b in nodelib::BUILTINS.iter().rev() {
            let spec = format!("node:{b}");
            let file = match self.node.module(&spec) {
                Some(Ok(file)) if self.module_vars.contains(&cjs::builtin_obj_id(file.file_name())) => Some(file),
                _ => None,
            };
            let bare = nodelib::builtin_name(b).is_some();
            let Some(Ok(k)) = file.map(|file| self.builtin_exports_of(n, file, &spec)) else {
                // A flat ASCII string for the names we must recognize but cannot provide. Each record
                // has its prefix policy and length, followed by the name without "node:".
                assert!(b.is_ascii() && (1..=94).contains(&b.len()));
                missing.push(if bare { '+' } else { '!' });
                missing.push(char::from(32 + b.len() as u8));
                missing.push_str(b);
                longest = longest.max(b.len());
                continue;
            };
            let mut test = e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(t))), Box::new(e(EK::Str(spec.clone())))));
            if bare {
                let bare = e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Read(t))), Box::new(e(EK::Str(b.to_string())))));
                test = e(EK::Logical { and: false, a: Box::new(test), b: Box::new(bare) });
            }
            linked.push((test, e(k)));
        }
        let mut out = e(EK::Undef);
        if !missing.is_empty() {
            missing.insert(0, char::from(32 + longest as u8));
            let known = e(EK::Call(Callee::Native("__tsn2_builtin_known".into(), 2), vec![e(EK::Read(t)), e(EK::Str(missing))]));
            out = e(EK::Cond(Box::new(known), Box::new(e(EK::Null)), Box::new(out)));
        }
        for (test, value) in linked {
            out = e(EK::Cond(Box::new(test), Box::new(value), Box::new(out)));
        }
        Ok(Some(EK::Block(vec![HStmt::Let(t, Some(arg))], Box::new(out))))
    }

    /// `id` is declared `const id = createRequire(…)` with node:module's createRequire.
    fn is_created_require(&mut self, id: P<Node>) -> Res<bool> {
        let Some(sym) = self.value_symbol(id) else { return Ok(false) };
        if sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) {
            return Ok(false);
        }
        let Some(d) = sym.declarations().first().copied() else { return Ok(false) };
        if d.kind() != Kind::VariableDeclaration || !d.parent().is_some_and(|l| l.flags().intersects(tsrs_ast::NodeFlags::Const)) || d.name().is_none_or(|x| x.kind() != Kind::Identifier) {
            return Ok(false);
        }
        let Some(mut init) = d.initializer() else { return Ok(false) };
        while matches!(init.kind(), Kind::ParenthesizedExpression | Kind::AsExpression | Kind::SatisfiesExpression | Kind::NonNullExpression | Kind::TypeAssertionExpression) {
            let Some(x) = init.expression() else { return Ok(false) };
            init = x;
        }
        if init.kind() != Kind::CallExpression || init.question_dot_token().is_some() {
            return Ok(false);
        }
        let f = init.as_call_expression().expression;
        let Some(want) = self.create_require_id(id)? else { return Ok(false) };
        let got = match f.kind() {
            Kind::Identifier => match self.value_symbol(f) {
                Some(s) if s.flags().intersects(tsrs_ast::SymbolFlags::Alias) => self.node_resolve(f, s)?,
                _ => None,
            },
            Kind::PropertyAccessExpression if f.question_dot_token().is_none() => match self.node_callee(f)? {
                Some(Callee::Func(x)) => Some(x),
                _ => None,
            },
            _ => None,
        };
        Ok(got == Some(want))
    }

    /// The identity of node:module's `createRequire` (None: lib has no node:module in this program).
    pub(super) fn create_require_id(&mut self, n: P<Node>) -> Res<Option<DeclId>> {
        let Some(Ok(f)) = self.node.module("module") else { return Ok(None) };
        let Some(d) = self.node_export(f, "createRequire") else { return Ok(None) };
        self.node_decl_id(n, d).map(Some)
    }
}
