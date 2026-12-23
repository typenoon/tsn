//! HIR: a CommonJS file's `require` as a value — `factory(require, exports)` in a UMD wrapper, `var r = require; r("x")`,
//! `require(expr)`. The function object (one per file, made by the file's `load`) maps a specifier to what `require("lit")`
//! of it compiles to, over the specifiers the file's text has as one-argument calls (npm::specifiers). Any other
//! specifier would load JavaScript at run time, so it stops explicitly. The wrapper's own
//! `require.resolve("lit")` stays static unless the resolver or loader escapes. In that case,
//! `load` installs the per-file resolver from node:module on the real require function.
//! Direct `require.main`, `require.extensions` and indexed `require.cache[key]` reads have their own lowering.
use super::cjs::cjs_id;
use super::*;
use crate::npm;

fn e(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

fn stop(what: HExpr) -> HStmt {
    HStmt::Expr(e(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![what])))
}

impl Lower<'_> {
    /// The name `require` (the wrapper's binding) other than in `require("lit")`.
    pub(super) fn require_value(&mut self, n: P<Node>) -> Res<DeclId> {
        let file = self.file.file_name();
        let member = n.parent().is_some_and(|p| matches!(p.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression) && p.expression() == Some(n));
        let resolver = self.npm.resolver_value.contains(file) && n.parent().is_some_and(npm::is_resolve_member);
        let probe = n.parent().is_some_and(npm::require_feature_probe);
        let main = n.parent().is_some_and(|p| p.kind() == Kind::PropertyAccessExpression && p.as_property_access_expression().name.text() == "main");
        if (member && !resolver && !probe && !main) || !self.npm.require_value.contains(file) {
            return self.err(n, "`require` other than called with a string literal, or used as a value");
        }
        Ok(cjs_id(file, "require"))
    }

    /// `require.resolve(spec)` in a CommonJS file: a literal specifier is resolved now, as Node would from this file (the
    /// path, or the name of a built-in module; nothing is added to the program); one that names nothing throws
    /// MODULE_NOT_FOUND at the call. A computed specifier or the options argument would need the loader at run time: the
    /// program stops there.
    pub(super) fn require_resolve_call(&mut self, n: P<Node>) -> Res<Option<EK>> {
        let c = n.as_call_expression();
        if c.expression.kind() != Kind::PropertyAccessExpression || n.question_dot_token().is_some() || c.expression.question_dot_token().is_some() {
            return Ok(None);
        }
        let pa = c.expression.as_property_access_expression();
        if pa.name.kind() != Kind::Identifier || pa.name.text() != "resolve" || !self.is_cjs_require(pa.expression) {
            return Ok(None);
        }
        // The property can change via an alias. Lower an ordinary method call
        // (including its receiver) instead of folding the original resolver.
        if self.npm.resolver_value.contains(self.file.file_name()) {
            return Ok(None);
        }
        let args = c.arguments.nodes();
        if args.len() != 1 || !matches!(args[0].kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
            let what = "require.resolve of a computed specifier or with options (no module loader at run time)";
            return Ok(Some(EK::Call(Callee::Native("__tsn2_unsupported".into(), 1), vec![e(EK::Str(what.into()))])));
        }
        let spec = args[0].text().to_string();
        if crate::nodelib::builtin_name(&spec).is_some() {
            return Ok(Some(EK::Str(spec)));
        }
        let file = self.file.file_name().to_string();
        let dir = std::path::Path::new(&file).parent().unwrap_or(std::path::Path::new("/"));
        Ok(Some(match crate::resolve::resolve(&crate::resolve::OsFs, dir, &spec, crate::resolve::Kind::Require) {
            Ok(p) => EK::Str(p.to_string_lossy().to_string()),
            Err(crate::resolve::Error(_, Some(failure))) => self.cjs_resolution_error(n, *failure),
            Err(_) => self.module_not_found(n, &spec),
        }))
    }

    /// A CJS entry's original loader record is visible to all wrappers, even during initialization.
    /// For an ES entry, require.main is undefined. An escaped require can have its own property replaced.
    /// extensions: the program's one object with Node's three keys (rt/tsn2_node.h): its loaders stop the program,
    /// and what a library registers in it (handlebars' `.hbs`) is never called, as no file is loaded at run time.
    pub(super) fn require_prop(&mut self, n: P<Node>) -> Res<Option<EK>> {
        if n.kind() != Kind::PropertyAccessExpression || n.question_dot_token().is_some() {
            return Ok(None);
        }
        let pa = n.as_property_access_expression();
        if pa.name.kind() != Kind::Identifier || !self.is_cjs_require(pa.expression) {
            return Ok(None);
        }
        let file = self.file.file_name().to_string();
        match pa.name.text() {
            "cache" => self.unsupported_cache(n).map(Some),
            "main" if !self.npm.require_value.contains(&file) => Ok(Some(super::cjs::require_main(&self.npm))),
            "extensions" => Ok(Some(EK::Call(Callee::Native("__tsn2_require_extensions".into(), 0), vec![]))),
            _ => Ok(None),
        }
    }

    /// The cache object is never exposed. Keep the unsupported use visible
    /// to check, and throw at the access in a native build (including delete).
    pub(super) fn unsupported_cache(&mut self, n: P<Node>) -> Res<EK> {
        self.unsupported_cjs(n, "this use of require.cache (only direct indexed reads without a first-class require are supported)")
    }

    /// `RegExp.$1` … `RegExp.$9`, `RegExp.lastMatch`, `.leftContext`, `.rightContext`, `.lastParen`, `.input` / `.$_` (the
    /// legacy static properties, read off the global `RegExp`): the last match's text. A program with such a read keeps
    /// every match's subject and offsets (rt/tsn2_regex.h TSN2_RELEGACY, defined through lir_opt.rs's link set by the
    /// native's name); other programs keep nothing.
    pub(super) fn regexp_legacy(&mut self, n: P<Node>) -> Option<EK> {
        if n.question_dot_token().is_some() {
            return None;
        }
        let pa = n.as_property_access_expression();
        let o = pa.expression;
        if pa.name.kind() != Kind::Identifier || o.kind() != Kind::Identifier || o.text() != "RegExp" || names::lexical_lookup(o, "RegExp").is_some() {
            return None;
        }
        let which = match pa.name.text() {
            "lastMatch" => 0.0,
            "leftContext" => 10.0,
            "rightContext" => 11.0,
            "lastParen" => 12.0,
            "input" | "$_" => 13.0,
            t if t.len() == 2 && t.starts_with('$') && (b'1'..=b'9').contains(&t.as_bytes()[1]) => (t.as_bytes()[1] - b'0') as f64,
            _ => return None,
        };
        Some(EK::Call(Callee::Native("__tsn2_relegacy_get".into(), 1), vec![e(EK::Num(which))]))
    }

    /// The statements of a file's `load` that make its `require` function.
    pub(super) fn require_fn(&mut self, mut resolver: Option<HExpr>) -> Vec<HStmt> {
        let file = self.file.file_name().to_string();
        if !self.npm.require_value.contains(&file) {
            return vec![];
        }
        let spec = Var::Local(cjs_id(&file, "require:specifier"));
        let mut cases: Vec<(Option<HExpr>, Vec<HStmt>)> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for (a, kind) in npm::specifiers(self.file) {
            let text = a.text().to_string();
            if kind != crate::resolve::Kind::Require || seen.contains(&text) {
                continue;
            }
            // (a specifier this call form refuses keeps the stop below)
            if let Ok(Some(k)) = self.require_lit(a, &text) {
                cases.push((Some(e(EK::Str(text.clone()))), vec![HStmt::Return(Some(e(k)))]));
            }
            seen.push(text);
        }
        let name = e(EK::Cond(
            Box::new(e(EK::Bin(BinOp::StrictEq, Box::new(e(EK::Unary(UnOp::Typeof, Box::new(e(EK::Read(spec)))))), Box::new(e(EK::Str("string".into())))))),
            Box::new(e(EK::Read(spec))),
            Box::new(e(EK::Unary(UnOp::Typeof, Box::new(e(EK::Read(spec)))))),
        ));
        let what = EK::Template(vec!["require(\"".into(), format!("\") through a `require` value in {file}, a specifier that names no module of the program (no module loader at run time)")], vec![name]);
        let body = vec![HStmt::Switch { disc: e(EK::Read(spec)), cases }, stop(e(what)), HStmt::Return(Some(e(EK::Undef)))];
        let func = |id: DeclId, name: &str, params: Vec<Var>, body: Vec<HStmt>| HFunc { id, kind: FnKind::Method, inst_hint: 0, length: params.len() as u32, name: name.into(), params, rest: false, body, captures: vec![], gk: super::GenKind::None };
        let var = Var::Module(cjs_id(&file, "require"));
        let f = func(cjs_id(&file, "require()"), "require", vec![spec], body);
        let mut out = vec![HStmt::Expr(e(EK::Assign(Place::Var(var), None, Box::new(e(EK::Func(Box::new(f)))))))];
        for p in ["resolve", "main", "extensions", "cache"] {
            if p == "main" {
                out.push(HStmt::Expr(e(EK::Assign(Place::Prop(Box::new(e(EK::Read(var))), Key::Name(p.into())), None, Box::new(e(super::cjs::require_main(&self.npm)))))));
                continue;
            }
            if p == "resolve" && let Some(resolve) = resolver.take() {
                out.push(HStmt::Expr(e(EK::Assign(Place::Prop(Box::new(e(EK::Read(var))), Key::Name(p.into())), None, Box::new(resolve)))));
                continue;
            }
            let get = func(cjs_id(&file, &format!("require.{p}")), p, vec![], vec![stop(e(EK::Str(format!("require.{p} of a `require` value")))), HStmt::Return(Some(e(EK::Undef)))]);
            let desc = EK::Object(vec![(Key::Name("get".into()), e(EK::Func(Box::new(get)))), (Key::Name("enumerable".into()), e(EK::Bool(true))), (Key::Name("configurable".into()), e(EK::Bool(true)))]);
            let def = EK::Call(Callee::Method(Box::new(e(EK::Global("Object".into()))), Key::Name("defineProperty".into())), vec![e(EK::Read(var)), e(EK::Str(p.into())), e(desc)]);
            out.push(HStmt::Expr(e(def)));
        }
        out
    }
}
