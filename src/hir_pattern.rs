//! HIR lowering of destructuring (binding patterns in declarations / parameters, assignment patterns) and of the
//! primitives it shares with spread and iteration (`EK::Prim`). Temporaries are hidden locals named after their node.
use super::*;

/// Runtime primitives on generic values (MIR `Op::Prim`, runtime rt/tsn2_syn.h). Operands are evaluated in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Prim {
    /// (v) → v; TypeError for undefined / null (destructuring)
    RequireObjectCoercible,
    /// (target, source, excluded keys array) → target: CopyDataProperties (object rest / spread)
    CopyDataProperties,
    /// (v) → an iterator record (GetIterator(v, sync))
    GetIterator,
    /// (it) → true when the iterator produced a value (IteratorStep; the value is kept in the record)
    IterStep,
    /// (it) → the value of the last successful step
    IterValue,
    /// (it) → next value, or undefined when done (array destructuring)
    IterNextOrUndef,
    /// (it) → undefined: elision steps without observing the result's value
    IterSkip,
    /// (it) → array of the remaining values
    IterRest,
    /// (it) → undefined: IteratorClose when the iterator is not done
    IterClose,
    /// (it) → undefined: IteratorClose on a throw completion (errors of `return` are dropped)
    IterCloseQuiet,
    /// (v) → an async iterator record (GetIterator(v, async); a sync iterable is wrapped: CreateAsyncFromSyncIterator)
    GetAsyncIterator,
    /// (it) → what the step awaits: next()'s result, or the sync iterator's next value
    AsyncIterNext,
    /// (it, awaited) → true when the iteration is done; else the value is kept in the record (IterValue)
    AsyncIterDone,
    /// (it) → true when `return` was called and its result (kept as IterValue) must be awaited
    AsyncCloseStart,
    /// the same on a throw completion: errors of getting / calling `return` are dropped
    AsyncCloseStartQuiet,
    /// (awaited result of return()) → undefined; TypeError unless an object
    AsyncCloseCheck,
    /// (argument array) → the arguments object (hir_args.rs)
    MakeArguments,
    /// (argument array) → number: arguments.length without allocating the arguments object
    ArgsLen,
    /// (argument array, i) → the argument at i or undefined
    ArgAt,
    /// (argument array, k) → arguments[k] without allocating the arguments object
    ArgElem,
    /// (argument array, i) → array of the arguments from i on (a rest parameter)
    ArgsFrom,
    /// (f, this, argument array) → f.apply(this, arguments) when evaluating `this` cannot throw
    ApplyArgs,
    /// (f, apply method, this, argument array) → f.apply(this, arguments)
    ApplyArgsM,
    /// (arguments object, i, getter, setter) → undefined: sloppy-mode mapped parameter slot
    MapArg,
    /// (array, iterable) → array: append every value (array literal / argument spread)
    AppendSpread,
    /// (array, v) → array: append one value
    Append,
    /// (array) → array: length + 1 (a hole in an array literal)
    AppendHole,
    /// (f, this, args array) → [[Call]] with a spread argument list
    Apply,
    /// (f, args array, newTarget, callee text) → [[Construct]] with a spread argument list
    ConstructApply,
    /// (args array) → undefined: console.log with a spread argument list
    LogApply,
    /// (object, v) → undefined: `__proto__: v` in an object literal ([[SetPrototypeOf]] when v is an object or null)
    LitProto,
    /// (o) → the object's for-in key list as an iterator record (EnumerateObjectProperties, Node's order)
    ForInKeys,
    /// (it) → true when the for-in iterator produced a key (fast path over cached hidden-class enum table)
    ForInStep,
    /// (o, key) → boolean: delete o[key] (strict)
    Delete,
    /// (v) → ToPropertyKey(v) (computed class field names, evaluated once)
    ToPropertyKey,
    /// (cooked array, raw array) → the template object of a tagged template site
    TemplateObject,
}

impl Prim {
    pub fn rt(self) -> &'static str {
        match self {
            Prim::RequireObjectCoercible => "tsn2_require_obj_coercible",
            Prim::CopyDataProperties => "tsn2_copy_data_props",
            Prim::GetIterator => "tsn2_get_iterator",
            Prim::IterStep => "tsn2_iter_step",
            Prim::IterValue => "tsn2_iter_value",
            Prim::IterNextOrUndef => "tsn2_iter_next_or_undef",
            Prim::IterSkip => "tsn2_iter_skip",
            Prim::IterRest => "tsn2_iter_rest",
            Prim::IterClose => "tsn2_iter_close",
            Prim::IterCloseQuiet => "tsn2_iter_close_quiet",
            Prim::MakeArguments => "tsn2_make_arguments",
            Prim::ArgsLen => "tsn2_args_len",
            Prim::GetAsyncIterator => "tsn2_get_async_iterator",
            Prim::AsyncIterNext => "tsn2_async_iter_next",
            Prim::AsyncIterDone => "tsn2_async_iter_done",
            Prim::AsyncCloseStart => "tsn2_async_close_start",
            Prim::AsyncCloseStartQuiet => "tsn2_async_close_start_quiet",
            Prim::AsyncCloseCheck => "tsn2_async_close_check",
            Prim::ArgAt => "tsn2_arg_at",
            Prim::ArgElem => "tsn2_arg_elem",
            Prim::ArgsFrom => "tsn2_args_from",
            Prim::ApplyArgs => "tsn2_apply_args",
            Prim::ApplyArgsM => "tsn2_apply_args_m",
            Prim::MapArg => "tsn2_map_arg",
            Prim::AppendSpread => "tsn2_append_spread",
            Prim::Append => "tsn2_append",
            Prim::AppendHole => "tsn2_append_hole",
            Prim::Apply => "tsn2_apply",
            Prim::ConstructApply => "tsn2_construct_apply",
            Prim::LogApply => "tsn2_console_log_apply",
            Prim::LitProto => "tsn2_lit_proto",
            Prim::ForInKeys => "tsn2_forin_keys",
            Prim::ForInStep => "tsn2_forin_step",
            Prim::Delete => "tsn2_delete",
            Prim::ToPropertyKey => "tsn2_to_property_key",
            Prim::TemplateObject => "tsn2_template_object",
        }
    }
}

fn mk(k: EK) -> HExpr {
    HExpr { k, ty: HTy::Other }
}
pub(super) fn prim(p: Prim, args: Vec<HExpr>) -> HExpr {
    mk(EK::Prim(p, args))
}

/// The declarations an identifier or binding pattern introduces (the VariableDeclaration / Parameter itself for a plain
/// identifier, BindingElements inside patterns).
pub fn binding_decls(decl: P<Node>) -> Vec<P<Node>> {
    fn walk(owner: P<Node>, name: P<Node>, out: &mut Vec<P<Node>>) {
        match name.kind() {
            Kind::Identifier => out.push(owner),
            Kind::ObjectBindingPattern | Kind::ArrayBindingPattern => {
                for &e in name.elements() {
                    if e.kind() == Kind::BindingElement
                        && let Some(n) = e.as_binding_element().name()
                    {
                        walk(e, n, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Some(n) = decl.name() {
        walk(decl, n, &mut out);
    }
    out
}

/// `__proto__: v` / `"__proto__": v` in an object literal (not computed, not shorthand): sets the [[Prototype]]
pub fn is_proto_setter(p: P<Node>) -> bool {
    p.kind() == Kind::PropertyAssignment && p.name().is_some_and(|n| matches!(n.kind(), Kind::Identifier | Kind::StringLiteral) && n.text() == "__proto__")
}

pub fn is_pattern(n: P<Node>) -> bool {
    matches!(n.kind(), Kind::ObjectBindingPattern | Kind::ArrayBindingPattern)
}

impl Lower<'_> {
    /// A hidden local temporary owned by node n.
    pub(super) fn tmp(&self, n: P<Node>, tag: &str) -> Var {
        let mut h = crate::driver::Fnv::new();
        h.field(crate::hir::id_file(self.file.file_name()).as_bytes()).field(&crate::hir::identity::key(n).to_le_bytes()).field(&(n.kind() as u32).to_le_bytes()).field(tag.as_bytes());
        Var::Local(DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0)))
    }

    /// `v === undefined ? init : v` with v in a temporary (default values of patterns and parameters).
    fn with_default(&mut self, at: P<Node>, v: HExpr, init: Option<P<Node>>, name: Option<&str>, out: &mut Vec<HStmt>) -> Res<HExpr> {
        let Some(init) = init else { return Ok(v) };
        let t = self.tmp(at, "dflt");
        out.push(HStmt::Let(t, Some(v)));
        let d = match name {
            Some(nm) => self.expr_named(init, nm)?,
            None => self.expr(init)?,
        };
        let is_undef = mk(EK::Bin(BinOp::StrictEq, Box::new(mk(EK::Read(t))), Box::new(mk(EK::Undef))));
        Ok(mk(EK::Cond(Box::new(is_undef), Box::new(d), Box::new(mk(EK::Read(t))))))
    }

    /// Finish an array binding or assignment pattern. The record is acquired *outside* the
    /// protected region. A failed next/done/value marks it done in the runtime, so only
    /// failures of the consumer (defaults, nested patterns, references and stores) close it.
    fn finish_array_pattern(&self, n: P<Node>, it: Var, start: usize, out: &mut Vec<HStmt>) {
        let close = |p| HStmt::Expr(prim(p, vec![mk(EK::Read(it))]));
        // Keep plain [a, b] patterns in one block for tuple prediction and pair folding.
        // Match the lowered operations, not just identifiers in the source: a type check
        // or a property store can still throw. Local/cell/module writes never call JS.
        let plain = out[start..].iter().all(|s| {
            let v = match s {
                HStmt::Let(_, Some(v)) => v,
                HStmt::Expr(HExpr { k: EK::Assign(Place::Var(_), None, v), .. }) => v.as_ref(),
                HStmt::Expr(v) => v,
                _ => return false,
            };
            match &v.k {
                EK::Prim(Prim::IterNextOrUndef | Prim::IterSkip | Prim::IterRest, args) =>
                    matches!(args.as_slice(), [HExpr { k: EK::Read(r), .. }] if *r == it),
                EK::Bool(_) => true, // module initialization flag
                _ => false,
            }
        });
        if plain {
            out.push(close(Prim::IterClose));
            return;
        }
        let body = out.split_off(start);
        let e = self.tmp(n, "iter_exc");
        // Preserve the original throw even when looking up or calling return throws.
        // A generator can also be resumed by .return() during a yield in the pattern:
        // it must run the normal close, whose error wins over the return completion.
        // Both closes set [[Done]] first, so the finally after a throw is a no-op.
        out.push(HStmt::Try {
            body,
            catch: Some((Some(e), vec![close(Prim::IterCloseQuiet), HStmt::Throw(mk(EK::Read(e)), u32::MAX)])),
            finally: Some(vec![close(Prim::IterClose)]),
        });
    }

    /// Bind (declarations / parameters: `decl` = the BindingElement / VariableDeclaration / Parameter owning `name`)
    /// the value `v` to a binding name.
    pub(super) fn bind(&mut self, decl: P<Node>, name: P<Node>, v: HExpr, out: &mut Vec<HStmt>) -> Res<()> {
        match name.kind() {
            Kind::Identifier => {
                let id = self.binding_id(decl);
                let v = self.typed_binding(decl, name, v);
                out.push(HStmt::Let(self.var_of(id), Some(v)));
                self.tdz_mark(id, out);
                Ok(())
            }
            Kind::ObjectBindingPattern => {
                let src = self.tmp(name, "src");
                out.push(HStmt::Let(src, Some(prim(Prim::RequireObjectCoercible, vec![v]))));
                let mut seen: Vec<HExpr> = Vec::new();
                for &e in name.elements() {
                    let be = e.as_binding_element();
                    let target = be.name().unwrap();
                    if be.dot_dot_dot_token().is_some() {
                        let rest = prim(Prim::CopyDataProperties, vec![mk(EK::Object(vec![])), mk(EK::Read(src)), mk(EK::Array(seen.clone()))]);
                        self.bind(e, target, rest, out)?;
                        continue;
                    }
                    let kn = be.property_name().unwrap_or(target);
                    let key = self.key_once(e, kn, &mut seen, out)?;
                    let nm = match &key {
                        Key::Name(s) if target.kind() == Kind::Identifier => Some(target.text().to_string()).filter(|_| !s.is_empty()),
                        _ => None,
                    };
                    let got = mk(EK::Get(Box::new(mk(EK::Read(src))), key.clone()));
                    // (a declared `number` field read by the pattern: its check point, as `o.k` gets one)
                    let got = match &key {
                        Key::Name(k) if be.initializer().is_none() => self.field_num_bind(name, e, k, got),
                        _ => got,
                    };
                    let val = self.with_default(e, got, be.initializer(), nm.as_deref(), out)?;
                    self.bind(e, target, val, out)?;
                }
                Ok(())
            }
            Kind::ArrayBindingPattern => {
                let it = self.tmp(name, "iter");
                out.push(HStmt::Let(it, Some(prim(Prim::GetIterator, vec![v]))));
                let start = out.len();
                for &e in name.elements() {
                    if e.kind() == Kind::OmittedExpression || e.as_binding_element().name().is_none() {
                        out.push(HStmt::Expr(prim(Prim::IterSkip, vec![mk(EK::Read(it))])));
                        continue;
                    }
                    let be = e.as_binding_element();
                    let target = be.name().unwrap();
                    if be.dot_dot_dot_token().is_some() {
                        self.bind(e, target, prim(Prim::IterRest, vec![mk(EK::Read(it))]), out)?;
                        continue;
                    }
                    let got = prim(Prim::IterNextOrUndef, vec![mk(EK::Read(it))]);
                    let nm = (target.kind() == Kind::Identifier).then(|| target.text().to_string());
                    let val = self.with_default(e, got, be.initializer(), nm.as_deref(), out)?;
                    self.bind(e, target, val, out)?;
                }
                self.finish_array_pattern(name, it, start, out);
                Ok(())
            }
            _ => self.err(name, "binding name"),
        }
    }

    /// A property key of an object pattern, evaluated once; its value is remembered for a rest element.
    fn key_once(&mut self, at: P<Node>, kn: P<Node>, seen: &mut Vec<HExpr>, out: &mut Vec<HStmt>) -> Res<Key> {
        let key = self.prop_key(kn)?;
        Ok(match key {
            Key::Name(s) => {
                seen.push(mk(EK::Str(s.clone())));
                Key::Name(s)
            }
            Key::Expr(e) => {
                let t = self.tmp(at, "key");
                out.push(HStmt::Let(t, Some(*e)));
                seen.push(mk(EK::Read(t)));
                Key::Expr(Box::new(mk(EK::Read(t))))
            }
        })
    }

    /// An assignment pattern / target: assign `v` to it.
    pub(super) fn assign_to(&mut self, target: P<Node>, v: HExpr, out: &mut Vec<HStmt>) -> Res<()> {
        let mut target = target;
        while target.kind() == Kind::ParenthesizedExpression {
            target = target.expression().unwrap();
        }
        match target.kind() {
            Kind::ObjectLiteralExpression => {
                let src = self.tmp(target, "src");
                out.push(HStmt::Let(src, Some(prim(Prim::RequireObjectCoercible, vec![v]))));
                let mut seen: Vec<HExpr> = Vec::new();
                for &p in target.as_object_literal_expression().properties.nodes() {
                    match p.kind() {
                        Kind::ShorthandPropertyAssignment => {
                            let name = p.name().unwrap();
                            seen.push(mk(EK::Str(name.text().to_string())));
                            let got = mk(EK::Get(Box::new(mk(EK::Read(src))), Key::Name(name.text().to_string())));
                            let init = p.as_shorthand_property_assignment().object_assignment_initializer();
                            let val = self.with_default(p, got, init, Some(name.text()), out)?;
                            // the name's own symbol is the literal's property: the variable is the shorthand's value symbol
                            let d = self.c.get_shorthand_assignment_value_symbol(Some(p)).and_then(|s| s.value_declaration().or(s.declarations().first().copied()));
                            match d {
                                Some(d) if tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.file_name() == self.file.file_name()) && ns::ns_holder(d).is_none() => {
                                    let v = self.var_of(self.decl(d));
                                    out.push(HStmt::Expr(mk(EK::Assign(Place::Var(v), None, Box::new(val)))));
                                }
                                _ => self.assign_to(name, val, out)?,
                            }
                        }
                        Kind::PropertyAssignment => {
                            let key = self.key_once(p, p.name().unwrap(), &mut seen, out)?;
                            let (t, init) = split_default(p.initializer().unwrap());
                            let got = mk(EK::Get(Box::new(mk(EK::Read(src))), key));
                            self.assign_elem(p, t, got, init, out)?;
                        }
                        Kind::SpreadAssignment => {
                            let rest = prim(Prim::CopyDataProperties, vec![mk(EK::Object(vec![])), mk(EK::Read(src)), mk(EK::Array(seen.clone()))]);
                            self.assign_to(p.as_spread_assignment().expression, rest, out)?;
                        }
                        _ => return self.err(p, "assignment pattern member"),
                    }
                }
                Ok(())
            }
            Kind::ArrayLiteralExpression => {
                let it = self.tmp(target, "iter");
                out.push(HStmt::Let(it, Some(prim(Prim::GetIterator, vec![v]))));
                let start = out.len();
                for &e in target.as_array_literal_expression().elements.nodes() {
                    match e.kind() {
                        Kind::OmittedExpression => out.push(HStmt::Expr(prim(Prim::IterSkip, vec![mk(EK::Read(it))]))),
                        Kind::SpreadElement => {
                            let rest = prim(Prim::IterRest, vec![mk(EK::Read(it))]);
                            self.assign_to(e.as_spread_element().expression, rest, out)?;
                        }
                        _ => {
                            let (t, init) = split_default(e);
                            let got = prim(Prim::IterNextOrUndef, vec![mk(EK::Read(it))]);
                            self.assign_elem(e, t, got, init, out)?;
                        }
                    }
                }
                self.finish_array_pattern(target, it, start, out);
                Ok(())
            }
            _ => {
                let place = self.target(target)?;
                out.push(HStmt::Expr(mk(EK::Assign(place, None, Box::new(v)))));
                Ok(())
            }
        }
    }

    /// One element of an assignment pattern: a simple target's reference is evaluated before the value (spec order).
    fn assign_elem(&mut self, at: P<Node>, t: P<Node>, got: HExpr, init: Option<P<Node>>, out: &mut Vec<HStmt>) -> Res<()> {
        let t0 = strip_parens(t);
        if matches!(t0.kind(), Kind::ObjectLiteralExpression | Kind::ArrayLiteralExpression) {
            let val = self.with_default(at, got, init, None, out)?;
            return self.assign_to(t0, val, out);
        }
        let nm = (t0.kind() == Kind::Identifier).then(|| t0.text().to_string());
        let place = self.target(t0)?;
        let mut pre = Vec::new();
        let val = self.with_default(at, got, init, nm.as_deref(), &mut pre)?;
        // the place's object/key are evaluated by Assign itself before its value: the default's temporary is set inside
        let v = if pre.is_empty() { val } else { mk(EK::Block(pre, Box::new(val))) };
        out.push(HStmt::Expr(mk(EK::Assign(place, None, Box::new(v)))));
        Ok(())
    }

    /// `pattern = v` as an expression: the value is v.
    pub(super) fn destructuring_assign(&mut self, n: P<Node>, left: P<Node>, right: P<Node>) -> Res<HExpr> {
        let v = self.expr(right)?;
        let t = self.tmp(n, "rhs");
        let mut out = vec![HStmt::Let(t, Some(v))];
        self.assign_to(left, mk(EK::Read(t)), &mut out)?;
        Ok(mk(EK::Block(out, Box::new(mk(EK::Read(t))))))
    }

    /// Parameters: plain identifiers are positional; defaults, patterns and rest get a prologue. Returns (params,
    /// prologue, has rest).
    pub(super) fn params_full(&mut self, n: P<Node>) -> Res<(Vec<Var>, Vec<HStmt>, bool)> {
        let mut params = Vec::new();
        let mut pro = Vec::new();
        let mut rest = false;
        for &p in n.parameters() {
            let name = p.name().unwrap();
            // TS `this: T` parameter: a type annotation only
            if name.kind() == Kind::Identifier && name.text() == "this" {
                continue;
            }
            if p.as_parameter_declaration().dot_dot_dot_token().is_some() {
                rest = true;
            }
            if name.kind() == Kind::Identifier && p.initializer().is_none() {
                params.push(self.typed_param(p, &mut pro));
                continue;
            }
            // the positional value lives in a temporary; captured pattern bindings get their cells first
            let t = self.tmp(p, "param");
            params.push(t);
            let cells: Vec<DeclId> = binding_decls(p).iter().map(|d| self.decl(*d)).filter(|d| self.captured.contains(d)).collect();
            if !cells.is_empty() {
                pro.push(HStmt::Cells(cells));
            }
            let nm = (name.kind() == Kind::Identifier).then(|| name.text().to_string());
            let v = self.with_default(p, mk(EK::Read(t)), p.initializer(), nm.as_deref(), &mut pro)?;
            self.bind(p, name, v, &mut pro)?;
        }
        Ok((params, pro, rest))
    }
}

impl Lower<'_> {
    /// An array literal: elements, holes and spreads (appended in order after the plain prefix).
    pub(super) fn array_literal(&mut self, els: &[P<Node>]) -> Res<EK> {
        let mut prefix = Vec::new();
        let mut i = 0;
        while i < els.len() && !matches!(els[i].kind(), Kind::SpreadElement | Kind::OmittedExpression) {
            prefix.push(self.expr(els[i])?);
            i += 1;
        }
        if i == els.len() {
            return Ok(EK::Array(prefix));
        }
        let mut acc = mk(EK::Array(prefix));
        for &e in &els[i..] {
            acc = match e.kind() {
                Kind::OmittedExpression => prim(Prim::AppendHole, vec![acc]),
                Kind::SpreadElement => {
                    let v = self.expr(e.as_spread_element().expression)?;
                    prim(Prim::AppendSpread, vec![acc, v])
                }
                _ => {
                    let v = self.expr(e)?;
                    prim(Prim::Append, vec![acc, v])
                }
            };
        }
        Ok(acc.k)
    }

    /// The implementation of a module-level function called directly: (positional parameters, has rest)
    fn direct_arity(&mut self, callee: P<Node>, id: DeclId) -> Option<(usize, bool)> {
        let sym = self.c.get_symbol_at_location_exported(callee)?;
        let sym = self.aliased_symbol(sym);
        let d = sym.declarations().iter().copied().find(|d| d.kind() == Kind::FunctionDeclaration && d.body().is_some())?;
        let dfile = tsrs_ast::get_source_file_of_node(d).map(|f| f.file_name().to_string()).unwrap_or_default();
        if decl_id(&dfile, d) != id {
            return None;
        }
        let ps: Vec<P<Node>> = d.parameters().iter().copied().filter(|p| !(p.name().is_some_and(|x| x.kind() == Kind::Identifier && x.text() == "this"))).collect();
        let rest = ps.last().is_some_and(|p| p.as_parameter_declaration().dot_dot_dot_token().is_some());
        // a function using `arguments` takes its whole argument list as one rest array (hir_args.rs)
        if self.uses_args(d) {
            return Some((1, true));
        }
        Some((ps.len(), rest))
    }

    /// A call: spread arguments go through an argument array (Apply); direct calls match the callee's arity.
    pub(super) fn call(&mut self, n: P<Node>, target: Callee, args: &[P<Node>]) -> Res<HExpr> {
        let spread = args.iter().any(|a| a.kind() == Kind::SpreadElement);
        let target = match target {
            Callee::Func(id) => match self.direct_arity(n.as_call_expression().expression, id) {
                Some((np, false)) if !spread => return self.direct_call(n, id, np, args),
                _ => Callee::Value(Box::new(mk(EK::FuncRef(id)))),
            },
            t => t,
        };
        if !spread {
            let mut a = Vec::new();
            for &x in args {
                a.push(self.expr(x)?);
            }
            return Ok(self.mk(n, EK::Call(target, a)));
        }
        let k = match target {
            Callee::Value(f) => {
                let arr = mk(self.array_literal(args)?);
                EK::Prim(Prim::Apply, vec![*f, mk(EK::Undef), arr])
            }
            Callee::Method(o, key) => {
                let t = self.tmp(n, "this");
                let f = mk(EK::Get(Box::new(mk(EK::Read(t))), key));
                let arr = mk(self.array_literal(args)?);
                EK::Block(vec![HStmt::Let(t, Some(*o))], Box::new(prim(Prim::Apply, vec![f, mk(EK::Read(t)), arr])))
            }
            Callee::Builtin(Builtin::ConsoleLog) => EK::Prim(Prim::LogApply, vec![mk(self.array_literal(args)?)]),
            _ => return self.err(n, "spread arguments to this callee"),
        };
        Ok(self.mk(n, k))
    }

    fn direct_call(&mut self, n: P<Node>, id: DeclId, np: usize, args: &[P<Node>]) -> Res<HExpr> {
        let mut a = Vec::new();
        for &x in args {
            a.push(self.expr(x)?);
        }
        if a.len() <= np {
            while a.len() < np {
                a.push(mk(EK::Undef));
            }
            return Ok(self.mk(n, EK::Call(Callee::Func(id), a)));
        }
        // extra arguments are evaluated (in order) and dropped
        let mut pre = Vec::new();
        let mut kept = Vec::new();
        for (i, x) in a.into_iter().enumerate() {
            let t = self.tmp(n, &format!("arg{i}"));
            pre.push(HStmt::Let(t, Some(x)));
            if i < np {
                kept.push(mk(EK::Read(t)));
            }
        }
        let call = self.mk(n, EK::Call(Callee::Func(id), kept));
        Ok(HExpr { k: EK::Block(pre, Box::new(call)), ty: HTy::Other })
    }

    /// `new f(...args)` with spread arguments: ConstructApply(f, args, newTarget = f, text)
    pub(super) fn new_spread(&mut self, n: P<Node>, f: HExpr, args: &[P<Node>]) -> Res<EK> {
        let t = self.tmp(n, "ctor");
        let arr = mk(self.array_literal(args)?);
        let text = callee_text(self.file.text(), n.as_new_expression().expression);
        let ca = prim(Prim::ConstructApply, vec![mk(EK::Read(t)), arr, mk(EK::Read(t)), mk(EK::Str(text))]);
        Ok(EK::Block(vec![HStmt::Let(t, Some(f))], Box::new(ca)))
    }

    /// A call's arguments: the list, or (with spread elements) one argument array and `true`.
    pub(super) fn call_args(&mut self, args: &[P<Node>]) -> Res<(Vec<HExpr>, bool)> {
        if args.iter().any(|a| a.kind() == Kind::SpreadElement) {
            return Ok((vec![mk(self.array_literal(args)?)], true));
        }
        let mut a = Vec::new();
        for &x in args {
            a.push(self.expr(x)?);
        }
        Ok((a, false))
    }
}

impl Lower<'_> {
    /// An object literal with spreads or accessors: the plain prefix as one literal, then each member defined in order.
    pub(super) fn object_literal_general(&mut self, n: P<Node>) -> Res<EK> {
        let props = n.as_object_literal_expression().properties.nodes();
        let t = self.tmp(n, "obj");
        let mut out = vec![HStmt::Let(t, Some(mk(EK::Object(vec![]))))];
        if super::class::literal_uses_super(n) {
            // the home object of `super` in its methods: a cell per evaluation, set before any method closure is made
            let h = super::class::literal_home_id(self.file.file_name(), n);
            if self.captured.contains(&h) {
                out.insert(0, HStmt::Cells(vec![h]));
            }
            out.push(HStmt::Let(self.var_of(h), Some(mk(EK::Read(t)))));
        }
        let this = || mk(EK::Read(t));
        for &p in props {
            match p.kind() {
                Kind::SpreadAssignment => {
                    let v = self.expr(p.as_spread_assignment().expression)?;
                    out.push(HStmt::Expr(prim(Prim::CopyDataProperties, vec![this(), v, mk(EK::Array(vec![]))])));
                }
                Kind::GetAccessor | Kind::SetAccessor => {
                    let key = self.prop_key(p.name().unwrap())?;
                    let kind = if p.kind() == Kind::GetAccessor { MethodKind::Getter } else { MethodKind::Setter };
                    let mut hf = self.func(p, None)?;
                    hf.name = match &key {
                        Key::Name(s) => format!("{} {s}", if kind == MethodKind::Getter { "get" } else { "set" }),
                        _ => String::new(),
                    };
                    let f = mk(EK::Func(Box::new(hf)));
                    out.push(HStmt::Expr(mk(EK::Class(ClassEK::DefineMethod { target: Box::new(this()), key, f: Box::new(f), kind, enumerable: true }))));
                }
                _ if is_proto_setter(p) => {
                    let v = self.expr(p.initializer().unwrap())?;
                    out.push(HStmt::Expr(prim(Prim::LitProto, vec![this(), v])));
                }
                _ => {
                    // one plain member: evaluated like in a literal of its own, then CreateDataProperty
                    let single = self.object_member(p)?;
                    for (key, v) in single {
                        out.push(HStmt::Expr(mk(EK::Class(ClassEK::DefineField { target: Box::new(this()), key, v: Box::new(v) }))));
                    }
                }
            }
        }
        Ok(EK::Block(out, Box::new(this())))
    }
}

/// `t = d` in an assignment pattern element: (target, default)
fn split_default(e: P<Node>) -> (P<Node>, Option<P<Node>>) {
    if e.kind() == Kind::BinaryExpression && e.as_binary_expression().operator_token.kind() == Kind::EqualsToken {
        return (e.as_binary_expression().left, Some(e.as_binary_expression().right.get()));
    }
    (e, None)
}

fn strip_parens(mut e: P<Node>) -> P<Node> {
    while e.kind() == Kind::ParenthesizedExpression {
        e = e.expression().unwrap();
    }
    e
}

/// The property key of a BigInt literal (`{ 0x10n: v }` → "16"): its value in decimal.
pub fn bigint_key(text: &str) -> Option<String> {
    let t: String = text.trim_end_matches('n').chars().filter(|&c| c != '_').collect();
    let (radix, digits) = match t.get(..2).map(|p| p.to_ascii_lowercase()) {
        Some(p) if p == "0x" => (16, &t[2..]),
        Some(p) if p == "0o" => (8, &t[2..]),
        Some(p) if p == "0b" => (2, &t[2..]),
        _ => (10, &t[..]),
    };
    // little-endian base-1e9 limbs
    let mut limbs: Vec<u64> = vec![0];
    for c in digits.chars() {
        let mut carry = c.to_digit(radix)? as u64;
        for l in limbs.iter_mut() {
            let x = *l * radix as u64 + carry;
            *l = x % 1_000_000_000;
            carry = x / 1_000_000_000;
        }
        if carry > 0 {
            limbs.push(carry);
        }
    }
    let mut s = limbs.last().unwrap().to_string();
    for l in limbs.iter().rev().skip(1) {
        s.push_str(&format!("{l:09}"));
    }
    Some(s)
}
