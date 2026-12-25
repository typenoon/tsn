//! Declaration paths of a module's functions (AGO hints, src/hints.rs, docs/ago-v2.md): the name a hint file uses for a
//! function, from the source's nesting, never from a line: `f`, `C.m`, `C.static m`, `C.get x`, `C.constructor`, `outer.inner`,
//! `obj.m` (a method of an object literal bound to `obj`). An unnamed function or class is `$<k>`: the k-th unnamed one (source
//! order) among the unnamed scopes of its parent. Also each function's first line and parameter names (fuzzy matching of a
//! stale hint file: name + parameters).
use super::DeclId;
use rustc_hash::FxHashMap;
use tsrs_ast::{Kind, Node};
use tsrs_core::P;

#[derive(Clone, Debug)]
pub struct DeclPath {
    pub id: DeclId,
    /// segments joined with '.'
    pub path: String,
    /// 1-based line of the declaration's first token
    pub line: u32,
    /// source offset of the declaration (block lines in hints count from `line`)
    pub start: u32,
    pub params: Vec<String>,
    /// each parameter's annotated primitive kinds (P_* bits, `x: number`, `s: string | undefined`), 0 when not a plain
    /// primitive annotation or the parameter is optional / has a default / is a rest parameter (the declared-kind clones,
    /// predict.rs `pspec`); the annotation is not trusted: the clone's entry checks it
    pub ptys: Vec<u8>,
    /// Optional source-level checks. Never used to infer representations.
    pub borrow_checks: Vec<String>,
}

/// the primitive kinds an annotation names (P_* bits), when it names only primitives
pub(crate) fn ann_kinds(t: P<Node>) -> Option<u8> {
    use crate::predict::{P_BOOL, P_NULL, P_NUM, P_STR, P_UNDEF};
    Some(match t.kind() {
        Kind::NumberKeyword => P_NUM,
        Kind::StringKeyword => P_STR,
        Kind::BooleanKeyword => P_BOOL,
        Kind::UndefinedKeyword => P_UNDEF,
        Kind::ParenthesizedType => ann_kinds(t.type_node()?)?,
        Kind::LiteralType if t.as_literal_type_node().literal.kind() == Kind::NullKeyword => P_NULL,
        Kind::UnionType => {
            let mut k = 0;
            for &m in t.as_union_type_node().types().nodes().iter() {
                k |= ann_kinds(m)?;
            }
            k
        }
        _ => return None,
    })
}

fn ident(n: Option<P<Node>>) -> Option<String> {
    let n = n?;
    matches!(n.kind(), Kind::Identifier | Kind::StringLiteral | Kind::NumericLiteral | Kind::PrivateIdentifier | Kind::NoSubstitutionTemplateLiteral).then(|| n.text().to_string())
}

/// the name a binding gives an unnamed function / class / object literal: `const f = …`, `{ f: … }`, `f = …` in a class
fn bound(n: P<Node>) -> Option<String> {
    let p = n.parent()?;
    match p.kind() {
        Kind::VariableDeclaration | Kind::PropertyAssignment | Kind::PropertyDeclaration => ident(p.name()),
        Kind::ParenthesizedExpression => bound(p),
        _ => None,
    }
}

pub(super) fn is_scope(k: Kind) -> bool {
    matches!(k, Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ArrowFunction | Kind::MethodDeclaration | Kind::Constructor | Kind::GetAccessor | Kind::SetAccessor | Kind::ClassDeclaration | Kind::ClassExpression | Kind::ObjectLiteralExpression)
}

/// the node's own segment (None: unnamed)
pub(super) fn own(n: P<Node>) -> Option<String> {
    let st = |s: String| if tsrs_ast::has_static_modifier(n) { format!("static {s}") } else { s };
    match n.kind() {
        Kind::Constructor => Some("constructor".into()),
        Kind::MethodDeclaration => ident(n.name()).map(st),
        Kind::GetAccessor => ident(n.name()).map(|x| st(format!("get {x}"))),
        Kind::SetAccessor => ident(n.name()).map(|x| st(format!("set {x}"))),
        Kind::ObjectLiteralExpression => bound(n),
        _ => ident(n.name()).or_else(|| bound(n)),
    }
}

fn key(n: P<Node>) -> (u32, u32, u16) {
    (n.pos().source_offset().unwrap_or(0), n.end().source_offset().unwrap_or(0), n.kind() as u16)
}

/// The paths of the functions `nodes` (as hir_src.rs records them: a class node stands for its constructor).
pub fn paths(nodes: &[(DeclId, P<Node>)], text: &str) -> Vec<DeclPath> {
    // every scope node: the functions and their scope ancestors, in source order (a parent before its children)
    let mut all: FxHashMap<(u32, u32, u16), P<Node>> = FxHashMap::default();
    for &(_, n) in nodes {
        let mut x = Some(n);
        while let Some(a) = x {
            if is_scope(a.kind()) {
                all.entry(key(a)).or_insert(a);
            }
            x = a.parent();
        }
    }
    let mut order: Vec<P<Node>> = all.values().copied().collect();
    order.sort_by_key(|&n| (key(n).0, std::cmp::Reverse(key(n).1)));
    let mut path: FxHashMap<(u32, u32, u16), String> = FxHashMap::default();
    let mut anon: FxHashMap<String, u32> = FxHashMap::default();
    for n in order {
        let mut p = n.parent();
        while let Some(a) = p {
            if is_scope(a.kind()) {
                break;
            }
            p = a.parent();
        }
        let parent = p.and_then(|a| path.get(&key(a)).cloned()).unwrap_or_default();
        let seg = own(n).unwrap_or_else(|| {
            let c = anon.entry(parent.clone()).or_insert(0);
            *c += 1;
            format!("${}", *c - 1)
        });
        path.insert(key(n), if parent.is_empty() { seg } else { format!("{parent}.{seg}") });
    }
    let mut starts = vec![0usize];
    starts.extend(text.bytes().enumerate().filter(|b| b.1 == b'\n').map(|b| b.0 + 1));
    let line = |off: usize| starts.partition_point(|&s| s <= off) as u32;
    nodes
        .iter()
        .map(|&(id, n)| {
            let class = matches!(n.kind(), Kind::ClassDeclaration | Kind::ClassExpression);
            let p = path.get(&key(n)).cloned().unwrap_or_default();
            let f = if class { super::class::ctor_node(n) } else { Some(n) };
            let params = f.map(|f| f.parameters().iter().map(|p| ident(p.name()).unwrap_or_else(|| "_".into())).filter(|p| p != "this").collect()).unwrap_or_default();
            let ptys = f
                .map(|f| {
                    f.parameters()
                        .iter()
                        .filter(|p| ident(p.name()).as_deref() != Some("this"))
                        .map(|p| if p.question_token().is_some() || p.initializer().is_some() || p.as_parameter_declaration().dot_dot_dot_token().is_some() { 0 } else { p.type_node().and_then(ann_kinds).unwrap_or(0) })
                        .collect()
                })
                .unwrap_or_default();
            let pos = f.unwrap_or(n).pos().source_offset().unwrap_or(0) as usize;
            let start = crate::diag::skip_trivia(text, pos);
            let mut borrow_checks = borrow_tags(text.get(pos..start).unwrap_or_default());
            // A single arrow/function variable often has the comment before
            // the 'const' rather than before the initializer.
            if borrow_checks.is_empty() && matches!(n.kind(), Kind::ArrowFunction | Kind::FunctionExpression)
                && let Some(v) = n.parent().filter(|v| v.kind() == Kind::VariableDeclaration)
                && let Some(list) = v.parent().filter(|l| l.kind() == Kind::VariableDeclarationList)
                && list.as_variable_declaration_list().declarations.nodes().len() == 1
                && let Some(st) = list.parent().filter(|s| s.kind() == Kind::VariableStatement)
            {
                let pos = st.pos().source_offset().unwrap_or(0) as usize;
                borrow_checks = borrow_tags(text.get(pos..crate::diag::skip_trivia(text, pos)).unwrap_or_default());
            }
            DeclPath { id, path: if class { format!("{p}.constructor") } else { p }, line: line(start), start: start as u32, params, ptys, borrow_checks }
        })
        .collect()
}

// Only a JSDoc block immediately preceding the declaration. Require the
// tag at the start of its own line so prose/code examples do not opt in.
fn borrow_tags(trivia: &str) -> Vec<String> {
    if !trivia.contains("@tsnBorrow") { return vec![]; }
    let mut t = trivia.trim();
    let body = loop {
        if let Some(s) = t.strip_prefix("//") {
            t = s.split_once('\n').map_or("", |(_, after)| after.trim());
        } else if let Some(s) = t.strip_prefix("/*") && let Some((doc, after)) = s.split_once("*/") {
            t = after.trim();
            if t.is_empty() {
                let Some(body) = doc.strip_prefix('*') else { return vec![] };
                break body;
            }
        } else { return vec![]; }
    };
    let mut fenced = false;
    body.lines().filter_map(|line| {
        let line = line.trim().trim_start_matches('*').trim();
        if line.starts_with("```") { fenced = !fenced; return None; }
        if fenced { return None; }
        let mut words = line.split_whitespace();
        if words.next() != Some("@tsnBorrow") { return None; }
        Some(words.next().unwrap_or("").to_string())
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_attached_borrow_tags() {
        assert_eq!(borrow_tags("/** @tsnBorrow a */ "), ["a"]);
        assert_eq!(borrow_tags("/**\n * @tsnBorrow xs\n * @tsnBorrow ys\n */"), ["xs", "ys"]);
        for comment in ["// /** @tsnBorrow a */", "/**\n * ```ts\n * @tsnBorrow a\n * ```\n */",
                        "// @tsnBorrow a", "/* @tsnBorrow b */", "/** @tsnBorrow b */ /* skip */",
                        "/** example @tsnBorrow a */", "/** @tsnBorrowExtra b */"] {
            assert!(borrow_tags(comment).is_empty());
        }
    }
}
