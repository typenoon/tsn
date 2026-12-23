//! HIR lowering for exceptions, generators and async functions (docs/design-v2-ir.md §8.1): `throw`, `try`, `new`,
//! globals declared by the lib (.d.ts) files, `yield` / `await`, `instanceof`, and the source locations of operations
//! that may throw (Node's uncaught-error header names the line and column).
use super::*;
use super::pattern::binding_decls;
use tsrs_ast::functionflags::{FunctionFlags, get_function_flags};

pub(super) fn fn_kind(n: P<Node>) -> GenKind {
    let f = get_function_flags(Some(n));
    if f.contains(FunctionFlags::Invalid) {
        return GenKind::None;
    }
    match (f.contains(FunctionFlags::Generator), f.contains(FunctionFlags::Async)) {
        (true, true) => GenKind::AsyncGen,
        (true, false) => GenKind::Generator,
        (false, true) => GenKind::Async,
        _ => GenKind::None,
    }
}

/// Module facts the later stages need: error locations, the file URL, ES module or script, top-level await.
pub(super) fn finish_module(l: &mut Lower, m: &mut Module) {
    m.locs = std::mem::take(&mut l.locs);
    m.callees = std::mem::take(&mut l.callees);
    fill_locs(l.file, &mut m.locs);
    let path = l.file.file_name().to_string();
    let abs = std::fs::canonicalize(&path).map(|p| p.to_string_lossy().to_string()).unwrap_or(path);
    m.init_async = l.file.as_node().statements().iter().any(|s| has_await(*s));
    m.esm = crate::npm::has_esm_syntax(l.file);
    // Node runs `.ts` through TypeScript's transform (--experimental-transform-types) and reports error locations through
    // its source map: the file path, not the module URL
    // (a file of the compiler's lib directory: where it is under it, so that the generated C does not name the directory
    // tsn is installed in)
    let lib = crate::hir::lib_rel(&abs).or_else(|| crate::hir::lib_rel(l.file.file_name())).map(|r| format!("tsn:/lib/{r}"));
    m.url = lib.unwrap_or(abs);
}

/// `await` outside any function (top-level await).
fn has_await(n: P<Node>) -> bool {
    if is_fn(n.kind()) || n.kind() == Kind::ClassDeclaration {
        return false;
    }
    if n.kind() == Kind::AwaitExpression || (n.kind() == Kind::ForOfStatement && n.as_for_in_or_of_statement().await_modifier.is_some()) {
        return true;
    }
    let mut found = false;
    n.for_each_child(&mut |c| {
        found = found || has_await(c);
        found
    });
    found
}

impl Lower<'_> {
    pub(super) fn exc_stmt(&mut self, n: P<Node>, out: &mut Vec<HStmt>) -> Res<()> {
        match n.kind() {
            Kind::ThrowStatement => {
                let e = self.expr(n.as_throw_statement().expression())?;
                let off = self.loc(n);
                out.push(HStmt::Throw(e, off));
            }
            Kind::TryStatement => {
                let t = n.as_try_statement();
                let body = self.block(t.try_block())?;
                let catch = match t.catch_clause() {
                    Some(c) => {
                        let c = c.as_catch_clause();
                        let mut pre = Vec::new();
                        let v = match c.variable_declaration() {
                            Some(d) if d.name().map(|x| x.kind()) != Some(Kind::Identifier) => {
                                // catch ({ message }): the exception in a temporary, then the pattern bound from it
                                let t = self.tmp(d, "exc");
                                let cells: Vec<DeclId> = binding_decls(d).iter().map(|b| self.decl(*b)).filter(|b| self.captured.contains(b)).collect();
                                if !cells.is_empty() {
                                    pre.push(HStmt::Cells(cells));
                                }
                                self.bind(d, d.name().unwrap(), HExpr { k: EK::Read(t), ty: HTy::Other }, &mut pre)?;
                                Some(t)
                            }
                            Some(d) => {
                                let id = self.decl(d);
                                if self.captured.contains(&id) {
                                    // catch (err) captured by a closure: a fresh cell per entry of the handler, made
                                    // there (no block declares it), holding the exception
                                    let t = self.tmp(d, "exc");
                                    pre.push(HStmt::Cells(vec![id]));
                                    pre.push(HStmt::Let(self.var_of(id), Some(HExpr { k: EK::Read(t), ty: HTy::Other })));
                                    Some(t)
                                } else {
                                    Some(self.var_of(id))
                                }
                            }
                            None => None,
                        };
                        pre.extend(self.block(c.block())?);
                        Some((v, pre))
                    }
                    None => None,
                };
                let finally = t.finally_block().map(|f| self.block(f)).transpose()?;
                out.push(HStmt::Try { body, catch, finally });
            }
            _ => return self.err(n, "statement"),
        }
        Ok(())
    }

    pub(super) fn exc_expr(&mut self, n: P<Node>) -> Res<HExpr> {
        let k = match n.kind() {
            Kind::YieldExpression => {
                let y = n.as_yield_expression();
                let v = y.expression().map(|e| self.expr(e)).transpose()?.map(Box::new);
                EK::Yield(v, y.asterisk_token().is_some())
            }
            Kind::AwaitExpression => {
                // (top-level await: the module init is async, mir.rs build_module; entry module only, check_tla)
                EK::Await(Box::new(self.expr(n.as_await_expression().expression())?))
            }
            _ => return self.err(n, "expression"),
        };
        Ok(self.mk(n, k))
    }

    /// Wrap an operation that may throw with the source position Node reports for it: the property name of a member
    /// read / method call, the callee of a plain call.
    pub(super) fn exc_at(&mut self, n: P<Node>, e: HExpr) -> HExpr {
        let at = match n.kind() {
            Kind::PropertyAccessExpression => n.as_property_access_expression().name,
            Kind::ElementAccessExpression => n.as_element_access_expression().argument_expression,
            // `new`: where an Error's stack is captured
            Kind::NewExpression => n,
            Kind::CallExpression => {
                let c = n.as_call_expression().expression;
                let at = match c.kind() {
                    Kind::PropertyAccessExpression => c.as_property_access_expression().name,
                    Kind::ElementAccessExpression => c.as_element_access_expression().argument_expression,
                    _ => c,
                };
                let off = self.loc(at);
                self.callees.insert(off, call_text(c));
                at
            }
            // a free global read: its ReferenceError points at the name
            Kind::Identifier if matches!(e.k, EK::Global(_)) => n,
            // ++x.p / --x[k]: the property (as for a read)
            Kind::PrefixUnaryExpression if matches!(e.k, EK::Update { .. }) => match member_key(n.as_prefix_unary_expression().operand) {
                Some(k) => k,
                None if super::AUDIT_LOCS.load(std::sync::atomic::Ordering::Relaxed) => n,
                None => return e,
            },
            // x.p++: V8 reports the store at the end of the target (assignments: binary in hir.rs)
            Kind::PostfixUnaryExpression => match member_end(n.as_postfix_unary_expression().operand) {
                Some(off) => return self.at_end(off, e),
                None if super::AUDIT_LOCS.load(std::sync::atomic::Ordering::Relaxed) => n,
                None => return e,
            },
            Kind::PrefixUnaryExpression | Kind::ObjectLiteralExpression | Kind::ArrayLiteralExpression | Kind::ArrowFunction | Kind::FunctionExpression
                if super::AUDIT_LOCS.load(std::sync::atomic::Ordering::Relaxed) =>
            {
                n
            }
            _ => return e,
        };
        self.at_off(at, e)
    }

    /// `e` located at a source offset that is not a node's first token (the end of an assignment target)
    pub(super) fn at_end(&mut self, off: u32, e: HExpr) -> HExpr {
        // a node's end includes the whitespace after it
        let text = self.file.text().as_bytes();
        let mut o = (off as usize).min(text.len());
        while o > 0 && text[o - 1].is_ascii_whitespace() {
            o -= 1;
        }
        let off = o as u32;
        self.locs.entry(off).or_insert((0, 0, LineText::default()));
        let ty = e.ty;
        HExpr { k: EK::Loc(off, Box::new(e)), ty }
    }

    pub(super) fn at_off(&mut self, at: P<Node>, e: HExpr) -> HExpr {
        let off = self.loc(at);
        let ty = e.ty;
        HExpr { k: EK::Loc(off, Box::new(e)), ty }
    }

    /// Register the location of a node (its first token); line, column and text are filled in by finish_module.
    pub(super) fn loc(&mut self, n: P<Node>) -> u32 {
        let text = self.file.text();
        let off = crate::diag::skip_trivia(text, n.pos().source_offset().unwrap_or(0) as usize).min(text.len()) as u32;
        self.locs.entry(off).or_insert((0, 0, LineText::default()));
        off
    }
}

fn strip_parens(mut n: P<Node>) -> P<Node> {
    while n.kind() == Kind::ParenthesizedExpression {
        n = n.expression().unwrap();
    }
    n
}
/// The property name / key expression of a member target
fn member_key(n: P<Node>) -> Option<P<Node>> {
    let n = strip_parens(n);
    match n.kind() {
        Kind::PropertyAccessExpression => Some(n.as_property_access_expression().name),
        Kind::ElementAccessExpression => Some(n.as_element_access_expression().argument_expression),
        _ => None,
    }
}
/// The end offset of a member target
pub(super) fn member_end(n: P<Node>) -> Option<u32> {
    let n = strip_parens(n);
    match n.kind() {
        Kind::PropertyAccessExpression | Kind::ElementAccessExpression => n.end().source_offset(),
        _ => None,
    }
}
/// A callee as V8's CallPrinter shows it in "x is not a function" / "x is not a constructor".
fn call_text(n: P<Node>) -> String {
    match n.kind() {
        Kind::Identifier | Kind::PrivateIdentifier => n.text().to_string(),
        Kind::ThisKeyword => "this".into(),
        Kind::SuperKeyword => "super".into(),
        Kind::NullKeyword => "null".into(),
        Kind::TrueKeyword => "true".into(),
        Kind::FalseKeyword => "false".into(),
        Kind::NumericLiteral => n.text().to_string(),
        Kind::StringLiteral => format!("\"{}\"", n.text()),
        Kind::ParenthesizedExpression | Kind::NonNullExpression | Kind::AsExpression | Kind::SatisfiesExpression => call_text(n.expression().unwrap()),
        Kind::PropertyAccessExpression => {
            let p = n.as_property_access_expression();
            format!("{}.{}", call_text(p.expression), p.name.text())
        }
        Kind::ElementAccessExpression => {
            let e = n.as_element_access_expression();
            let a = e.argument_expression;
            if matches!(a.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
                format!("{}.{}", call_text(e.expression), a.text())
            } else {
                format!("{}[{}]", call_text(e.expression), call_text(a))
            }
        }
        Kind::CallExpression => format!("{}(...)", call_text(n.as_call_expression().expression)),
        _ => "(intermediate value)".into(),
    }
}

/// Line, column and the line's text as Node shows it (Node runs TypeScript with the types blanked out).
fn fill_locs(file: P<SourceFile>, locs: &mut std::collections::BTreeMap<u32, (u32, u32, LineText)>) {
    if locs.is_empty() {
        return;
    }
    let text = file.text();
    let tr = type_ranges(file.as_node(), text);
    // line starts (offsets are found by binary search: a minified file has few, very long lines and many locations)
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    // each line's text is made once and shared by its locations
    let mut lines: rustc_hash::FxHashMap<usize, LineText> = Default::default();
    for (&off, v) in locs.iter_mut() {
        // the offset as registered (loc() already skipped leading trivia; at_end may point at whitespace on purpose)
        let off = (off as usize).min(text.len());
        let li = starts.partition_point(|&s| s <= off) - 1;
        let ls = starts[li];
        let line = li + 1;
        let col = text[ls..off].len() + 1;
        let lt = lines
            .entry(li)
            .or_insert_with(|| {
                let le = text[ls..].find('\n').map(|i| ls + i).unwrap_or(text.len());
                let mut lt: Vec<u8> = text[ls..le].as_bytes().to_vec();
                // type ranges are sorted by start only within a walk: test them all, clipped to the line
                for &(a, b) in &tr {
                    for i in a.max(ls)..b.min(le) {
                        lt[i - ls] = b' ';
                    }
                }
                LineText::new(String::from_utf8_lossy(&lt).trim_end_matches('\r'))
            })
            .clone();
        *v = (line as u32, col as u32, lt);
    }
}

/// The text of a source line as Node shows it in an uncaught-error report. Shared (a minified file's line can be
/// megabytes long and named by thousands of locations) and named by its content hash: Debug prints the hash only (so a
/// function's MIR key stays small), and the C text names the line by `lt_<hash>`, defined once by `link`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LineText {
    pub hash: u64,
    pub text: std::sync::Arc<str>,
}

impl LineText {
    pub fn new(s: &str) -> LineText {
        let mut h = crate::driver::Fnv::new();
        h.field(s.as_bytes());
        LineText { hash: u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0), text: s.into() }
    }
    /// The C name of the line's text constant.
    pub fn cname(&self) -> String {
        format!("lt_{:016x}", self.hash)
    }
}

impl std::fmt::Debug for LineText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "lt_{:016x}", self.hash)
    }
}

/// Byte ranges of TypeScript-only syntax (type annotations, `as T`, `!`, type-only declarations) that Node's type
/// stripping replaces with spaces.
fn type_ranges(root: P<Node>, text: &str) -> Vec<(usize, usize)> {
    fn walk(n: P<Node>, text: &str, out: &mut Vec<(usize, usize)>) {
        let start = |x: P<Node>| crate::diag::skip_trivia(text, x.pos().source_offset().unwrap_or(0) as usize);
        let end = |x: P<Node>| x.end().source_offset().unwrap_or(0) as usize;
        match n.kind() {
            Kind::InterfaceDeclaration | Kind::TypeAliasDeclaration => {
                out.push((start(n), end(n)));
                return;
            }
            Kind::AsExpression | Kind::SatisfiesExpression => {
                let e = n.expression().unwrap();
                out.push((end(e), end(n)));
                walk(e, text, out);
                return;
            }
            Kind::NonNullExpression => {
                out.push((end(n) - 1, end(n)));
            }
            _ => {}
        }
        if let Some(t) = n.type_node()
            && !matches!(n.kind(), Kind::AsExpression | Kind::SatisfiesExpression | Kind::TypeAliasDeclaration)
        {
            // `: T` — from the colon
            let ts = start(t);
            let colon = text[..ts].rfind(':').unwrap_or(ts);
            out.push((colon, end(t)));
        }
        let mut kids = Vec::new();
        n.for_each_child(&mut |c| {
            kids.push(c);
            false
        });
        for c in kids {
            if tsrs_ast::is_type_node(c) {
                continue;
            }
            walk(c, text, out);
        }
    }
    let mut out = Vec::new();
    walk(root, text, &mut out);
    out
}
