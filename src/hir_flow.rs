//! HIR lowering of control-flow syntax: switch, labeled statements, for-of / for-in (iterator records), optional
//! chains, `void`, `delete`, tagged templates.
use super::pattern::{binding_decls, prim};
use super::*;

fn mk(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}

fn is_loop(k: Kind) -> bool {
    matches!(k, Kind::ForStatement | Kind::ForInStatement | Kind::ForOfStatement | Kind::WhileStatement | Kind::DoStatement)
}

/// The tagged templates of a file (each site has one template object: a module variable made before the module runs).
pub(super) fn template_sites(file: P<SourceFile>) -> Vec<P<Node>> {
    fn walk(n: P<Node>, out: &mut Vec<P<Node>>) {
        if n.kind() == Kind::TaggedTemplateExpression {
            out.push(n);
        }
        n.for_each_child(&mut |c| {
            walk(c, out);
            false
        });
    }
    let mut out = Vec::new();
    if file.text().contains('`') {
        walk(file.as_node(), &mut out);
    }
    out
}

/// The module variable holding a tagged template site's template object.
pub(super) fn template_site_id(file: &str, n: P<Node>) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(&crate::hir::identity::key(n).to_le_bytes()).field(b"<template object>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The raw text of a `…` literal (tsrs keeps none for it): back from the closing backtick to the opening one, the
/// first backtick not escaped by an odd number of backslashes.
fn no_subst_raw(text: &'static str, n: P<Node>) -> &'static str {
    let b = text.as_bytes();
    let end = (n.end().source_offset().unwrap_or(0) as usize).min(b.len());
    let close = end.saturating_sub(1);
    let mut i = close;
    while i > 0 {
        i -= 1;
        if b[i] == b'`' {
            let mut k = i;
            while k > 0 && b[k - 1] == b'\\' {
                k -= 1;
            }
            if (i - k) % 2 == 0 {
                return &text[i + 1..close];
            }
        }
    }
    ""
}

impl Lower<'_> {
    /// GetTemplateObject for every site of the module: the cooked strings (undefined for an invalid escape) with a
    /// non-enumerable `raw` array.
    pub(super) fn template_objects(&mut self, out: &mut Vec<HStmt>) {
        for site in template_sites(self.file) {
            let t = site.as_tagged_template_expression().template;
            let parts: Vec<P<Node>> = if t.kind() == Kind::TemplateExpression {
                let te = t.as_template_expression();
                std::iter::once(te.head).chain(te.template_spans.nodes().iter().map(|sp| sp.as_template_span().literal)).collect()
            } else {
                vec![t]
            };
            let mut cooked = Vec::new();
            let mut raw = Vec::new();
            for p in parts {
                let (txt, rawt, flags) = match p.kind() {
                    Kind::TemplateHead => (p.text(), p.as_template_head().raw_text(), p.as_template_head().template_flags()),
                    Kind::TemplateMiddle => (p.text(), p.as_template_middle().raw_text(), p.as_template_middle().template_flags()),
                    Kind::TemplateTail => (p.text(), p.as_template_tail().raw_text(), p.as_template_tail().template_flags()),
                    _ => (p.text(), no_subst_raw(self.file.text(), p), p.as_no_substitution_template_literal().template_flags()),
                };
                cooked.push(mk(if flags.intersects(tsrs_ast::TokenFlags::ContainsInvalidEscape) { EK::Undef } else { EK::Str(txt.to_string()) }));
                raw.push(mk(EK::Str(rawt.replace("\r\n", "\n").replace('\r', "\n"))));
            }
            let id = template_site_id(self.file.file_name(), site);
            out.push(HStmt::Let(Var::Module(id), Some(prim(Prim::TemplateObject, vec![mk(EK::Array(cooked)), mk(EK::Array(raw))]))));
        }
    }

    /// tag`a${x}b`: tag(templateObject, x) — a member tag is called as a method.
    pub(super) fn tagged_template(&mut self, n: P<Node>) -> Res<EK> {
        let tt = n.as_tagged_template_expression();
        let mut tag = tt.tag;
        while matches!(tag.kind(), Kind::ParenthesizedExpression | Kind::NonNullExpression | Kind::AsExpression | Kind::SatisfiesExpression | Kind::ExpressionWithTypeArguments) {
            tag = tag.expression().unwrap();
        }
        let callee = match tag.kind() {
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression if tag.expression().is_some_and(|e| e.kind() == Kind::SuperKeyword) => {
                return self.err(n, "a super member as template tag");
            }
            Kind::PropertyAccessExpression if tag.as_property_access_expression().name.kind() == Kind::PrivateIdentifier => {
                return self.err(n, "a private method as template tag");
            }
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                let (o, k) = self.member(tag)?;
                Callee::Method(Box::new(o), k)
            }
            _ => Callee::Value(Box::new(self.expr(tag)?)),
        };
        let mut args = vec![mk(EK::Read(Var::Module(template_site_id(self.file.file_name(), n))))];
        if tt.template.kind() == Kind::TemplateExpression {
            for &sp in tt.template.as_template_expression().template_spans.nodes() {
                args.push(self.expr(sp.as_template_span().expression)?);
            }
        }
        Ok(EK::Call(callee, args))
    }

    /// Statements of this file; Ok(false) when `n` is not one of them.
    pub(super) fn flow_stmt(&mut self, n: P<Node>, out: &mut Vec<HStmt>) -> Res<bool> {
        match n.kind() {
            Kind::SwitchStatement => {
                let sw = n.as_switch_statement();
                let disc = self.expr(sw.expression)?;
                let clauses = sw.case_block.as_case_block().clauses.nodes();
                // one scope for all clauses: cells and hoisted functions first
                let all: Vec<P<Node>> = clauses.iter().flat_map(|c| c.as_case_or_default_clause().statements.nodes().iter().copied()).collect();
                let mut pre = Vec::new();
                self.scope_prelude(&all, &mut pre)?;
                let mut cases = Vec::new();
                for &c in clauses {
                    let cl = c.as_case_or_default_clause();
                    let test = cl.expression().map(|e| self.expr(e)).transpose()?;
                    let mut body = Vec::new();
                    for &s in cl.statements.nodes() {
                        if s.kind() != Kind::FunctionDeclaration {
                            self.stmt(s, &mut body)?;
                        }
                    }
                    cases.push((test, body));
                }
                pre.push(HStmt::Switch { disc, cases });
                out.push(HStmt::Block(pre));
            }
            Kind::LabeledStatement => {
                let l = n.as_labeled_statement();
                let body = self.block(l.statement)?;
                out.push(HStmt::Labeled { label: l.label.text().to_string(), body, is_loop: is_loop(l.statement.kind()) });
            }
            Kind::BreakStatement => out.push(HStmt::BreakLabel(n.label().unwrap().text().to_string())),
            Kind::ContinueStatement => out.push(HStmt::ContinueLabel(n.label().unwrap().text().to_string())),
            Kind::ForOfStatement | Kind::ForInStatement => {
                let f = n.as_for_in_or_of_statement();
                let is_await = f.await_modifier.is_some();
                if is_await && tsrs_ast::get_containing_function(n).is_none() {
                    return self.err(n, "top-level for await");
                }
                let src = self.expr(f.expression)?;
                let it = self.tmp(n, "iter");
                let p = if is_await { Prim::GetAsyncIterator } else if n.kind() == Kind::ForOfStatement { Prim::GetIterator } else { Prim::ForInKeys };
                let mut block = vec![HStmt::Let(it, Some(prim(p, vec![src])))];
                let mut body = Vec::new();
                if is_await {
                    // for await: each step awaits next()'s result (or a sync iterator's value), then tests done
                    let r = self.tmp(n, "step");
                    body.push(HStmt::Let(r, Some(mk(EK::Await(Box::new(prim(Prim::AsyncIterNext, vec![mk(EK::Read(it))])))))));
                    body.push(HStmt::If(prim(Prim::AsyncIterDone, vec![mk(EK::Read(it)), mk(EK::Read(r))]), vec![HStmt::Break], vec![]));
                }
                let value = prim(Prim::IterValue, vec![mk(EK::Read(it))]);
                let init = f.initializer;
                if init.kind() == Kind::VariableDeclarationList {
                    let ds = init.as_variable_declaration_list().declarations.nodes();
                    let d = ds[0];
                    // a fresh binding per iteration: captured ones get a new cell at the start of each iteration
                    let cells: Vec<DeclId> = binding_decls(d).iter().map(|b| self.decl(*b)).filter(|b| self.captured.contains(b)).collect();
                    // (`var`: one binding for the whole function, its cell made at its start: hir_vars.rs)
                    if !cells.is_empty() && init.flags().intersects(tsrs_ast::NodeFlags::BlockScoped) {
                        body.push(HStmt::Cells(cells));
                    }
                    self.bind(d, d.name().unwrap(), value, &mut body)?;
                } else {
                    self.assign_to(init, value, &mut body)?;
                }
                body.extend(self.block(f.statement)?);
                let step_p = if n.kind() == Kind::ForInStatement { Prim::ForInStep } else { Prim::IterStep };
                let cond = if is_await { None } else { Some(prim(step_p, vec![mk(EK::Read(it))])) };
                let lp = HStmt::Loop { cond, body, step: None, test_first: true, per_iter: vec![] };
                if is_await {
                    // AsyncIteratorClose: `return` is called and its result awaited when the loop is left early; on a
                    // throw its errors (also a rejected result) are dropped
                    let e = self.tmp(n, "exc");
                    let off = self.loc(n);
                    let rd = |p: Prim| prim(p, vec![mk(EK::Read(it))]);
                    let awaited = || mk(EK::Await(Box::new(prim(Prim::IterValue, vec![mk(EK::Read(it))]))));
                    let quiet = HStmt::If(
                        rd(Prim::AsyncCloseStartQuiet),
                        vec![HStmt::Try { body: vec![HStmt::Expr(awaited())], catch: Some((None, vec![])), finally: None }],
                        vec![],
                    );
                    let normal = HStmt::If(rd(Prim::AsyncCloseStart), vec![HStmt::Expr(prim(Prim::AsyncCloseCheck, vec![awaited()]))], vec![]);
                    block.push(HStmt::Try {
                        body: vec![lp],
                        catch: Some((Some(e), vec![quiet, HStmt::Throw(mk(EK::Read(e)), off)])),
                        finally: Some(vec![normal]),
                    });
                } else if n.kind() == Kind::ForOfStatement {
                    // IteratorClose when the loop is left early: `return` of a user iterator on break / return /
                    // continue-outer (finally), and with its errors dropped on a throw (catch, then rethrow)
                    let e = self.tmp(n, "exc");
                    let off = self.loc(n);
                    let close = |p: Prim| HStmt::Expr(prim(p, vec![mk(EK::Read(it))]));
                    block.push(HStmt::Try {
                        body: vec![lp],
                        catch: Some((Some(e), vec![close(Prim::IterCloseQuiet), HStmt::Throw(mk(EK::Read(e)), off)])),
                        finally: Some(vec![close(Prim::IterClose)]),
                    });
                } else {
                    block.push(lp);
                }
                out.push(HStmt::Block(block));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Expressions of this file; Ok(None) when `n` is not one of them.
    pub(super) fn flow_expr(&mut self, n: P<Node>) -> Res<Option<EK>> {
        Ok(Some(match n.kind() {
            Kind::VoidExpression => EK::Seq(Box::new(self.expr(n.expression().unwrap())?), Box::new(mk(EK::Undef))),
            Kind::DeleteExpression => {
                let mut e = n.expression().unwrap();
                while e.kind() == Kind::ParenthesizedExpression {
                    e = e.expression().unwrap();
                }
                match e.kind() {
                    Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                        if e.flags().intersects(tsrs_ast::NodeFlags::OptionalChain) {
                            // `delete a?.b.c`: the chain's last link deletes; a short-circuit gives true
                            if e.kind() == Kind::PropertyAccessExpression && e.as_property_access_expression().name.kind() == Kind::PrivateIdentifier {
                                return self.err(e, "delete of a super / private reference");
                            }
                            let was = self.chain_del.replace(e);
                            let r = self.opt_chain(e);
                            self.chain_del = was;
                            return r.map(Some);
                        }
                        if e.expression().is_some_and(|x| x.kind() == Kind::SuperKeyword) || (e.kind() == Kind::PropertyAccessExpression && e.as_property_access_expression().name.kind() == Kind::PrivateIdentifier) {
                            return self.err(e, "delete of a super / private reference");
                        }
                        let (o, k) = self.member(e)?;
                        let kv = match k {
                            Key::Name(s) => mk(EK::Str(s)),
                            Key::Expr(x) => *x,
                        };
                        EK::Prim(Prim::Delete, vec![o, kv])
                    }
                    Kind::Identifier => return self.err(e, "delete of a variable"),
                    _ => EK::Seq(Box::new(self.expr(e)?), Box::new(mk(EK::Bool(true)))),
                }
            }
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression | Kind::CallExpression | Kind::NonNullExpression
                if n.flags().intersects(tsrs_ast::NodeFlags::OptionalChain) =>
            {
                self.opt_chain(n)?
            }
            _ => return Ok(None),
        }))
    }

    /// An optional chain `a?.b.c(d)?.[e]`: the links from the root out; a `?.` link short-circuits the rest of the
    /// chain to undefined when its object (or callee) is null / undefined.
    fn opt_chain(&mut self, n: P<Node>) -> Res<EK> {
        let mut links = Vec::new();
        let mut cur = n;
        while matches!(cur.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression | Kind::CallExpression | Kind::NonNullExpression)
            && cur.flags().intersects(tsrs_ast::NodeFlags::OptionalChain)
        {
            links.push(cur);
            cur = cur.expression().unwrap();
        }
        links.reverse();
        // `o.m?.()`: the root is a member read and the first link calls it: o is the call's this
        let mut r = cur;
        while matches!(r.kind(), Kind::ParenthesizedExpression | Kind::NonNullExpression) {
            r = r.expression().unwrap();
        }
        if links.first().is_some_and(|l| l.kind() == Kind::CallExpression)
            && matches!(r.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression)
            && !r.expression().is_some_and(|e| e.kind() == Kind::SuperKeyword)
            && !(r.kind() == Kind::PropertyAccessExpression && r.as_property_access_expression().name.kind() == Kind::PrivateIdentifier)
        {
            let (o, k) = self.member(r)?;
            let t = self.tmp(r, "obj");
            let got = mk(EK::Get(Box::new(mk(EK::Read(t))), k));
            let e = self.chain_from(&links, 0, got, Some(mk(EK::Read(t))))?;
            return Ok(EK::Block(vec![HStmt::Let(t, Some(o))], Box::new(e)));
        }
        let root = self.expr(cur)?;
        let e = self.chain_from(&links, 0, root, None)?;
        Ok(e.k)
    }

    /// The chain from link i on, applied to `cur`; `this` = the object `cur` was read from (for a call link).
    fn chain_from(&mut self, links: &[P<Node>], i: usize, cur: HExpr, this: Option<HExpr>) -> Res<HExpr> {
        let Some(&l) = links.get(i) else { return Ok(cur) };
        let optional = l.question_dot_token().is_some();
        if optional {
            // evaluate once, test, continue with the temporary (`this`, when present, is already a temporary)
            let t = self.tmp(l, "opt");
            let rest = self.chain_link(links, i, mk(EK::Read(t)), this)?;
            let test = mk(EK::Bin(BinOp::LooseEq, Box::new(mk(EK::Read(t))), Box::new(mk(EK::Null))));
            let short = if self.chain_del.is_some() && links.last().copied() == self.chain_del { EK::Bool(true) } else { EK::Undef };
            return Ok(mk(EK::Block(vec![HStmt::Let(t, Some(cur))], Box::new(mk(EK::Cond(Box::new(test), Box::new(mk(short)), Box::new(rest)))))));
        }
        self.chain_link(links, i, cur, this)
    }

    fn chain_link(&mut self, links: &[P<Node>], i: usize, cur: HExpr, this: Option<HExpr>) -> Res<HExpr> {
        let l = links[i];
        match l.kind() {
            Kind::NonNullExpression => self.chain_from(links, i + 1, cur, this),
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                if l.kind() == Kind::PropertyAccessExpression && l.as_property_access_expression().name.kind() == Kind::PrivateIdentifier {
                    return self.err(l, "private name in an optional chain");
                }
                let key = if l.kind() == Kind::PropertyAccessExpression {
                    Key::Name(l.as_property_access_expression().name.text().to_string())
                } else {
                    let a = l.as_element_access_expression().argument_expression;
                    match a.kind() {
                        Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => Key::Name(a.text().to_string()),
                        _ => Key::Expr(Box::new(self.expr(a)?)),
                    }
                };
                // a member followed by a call: keep the object as the call's this
                if links.get(i + 1).is_some_and(|c| c.kind() == Kind::CallExpression) {
                    let o = self.tmp(l, "obj");
                    let got = mk(EK::Get(Box::new(mk(EK::Read(o))), key));
                    let rest = self.chain_from(links, i + 1, got, Some(mk(EK::Read(o))))?;
                    return Ok(mk(EK::Block(vec![HStmt::Let(o, Some(cur))], Box::new(rest))));
                }
                if self.chain_del == Some(l) {
                    let kv = match key {
                        Key::Name(s) => mk(EK::Str(s)),
                        Key::Expr(x) => *x,
                    };
                    return Ok(prim(Prim::Delete, vec![cur, kv]));
                }
                let got = mk(EK::Get(Box::new(cur), key));
                self.chain_from(links, i + 1, got, None)
            }
            Kind::CallExpression => {
                let (a, spread) = self.call_args(l.as_call_expression().arguments.nodes())?;
                let this = this.unwrap_or(mk(EK::Undef));
                let call = if spread {
                    prim(Prim::Apply, vec![cur, this, a.into_iter().next().unwrap()])
                } else {
                    mk(EK::CallThis { f: Box::new(cur), this: Box::new(this), args: a })
                };
                self.chain_from(links, i + 1, call, None)
            }
            _ => self.err(l, "optional chain link"),
        }
    }

    /// A function expression / arrow. A named function expression that refers to itself binds its name to the closure
    /// (the funcEnv binding of InstantiateOrdinaryFunctionExpression): a cell holding the function object.
    pub(super) fn func_expr(&mut self, n: P<Node>) -> Res<EK> {
        if self.is_vm_script(n) {
            // a node:vm script: what the lowering refuses in it is refused when it runs (hir_vm.rs)
            let (in_func, chain_del) = (self.in_func, self.chain_del);
            return Ok(EK::Func(Box::new(match self.func(n, None) {
                Ok(f) => f,
                Err(why) => {
                    (self.in_func, self.chain_del) = (in_func, chain_del);
                    self.vm_refused(n, &why)
                }
            })));
        }
        let f = self.func(n, None)?;
        let id = f.id;
        if n.kind() != Kind::FunctionExpression || n.name().is_none() || !self.captured.contains(&id) {
            return Ok(EK::Func(Box::new(f)));
        }
        let fe = mk(EK::Func(Box::new(f)));
        Ok(EK::Block(vec![HStmt::Cells(vec![id]), HStmt::Let(Var::Cell(id), Some(fe))], Box::new(mk(EK::Read(Var::Cell(id))))))
    }
}
