//! `tsn audit`: static type-divergence and deoptimization diagnostics over compiled LIR and specialization facts.
//!
//! Runs the full frontend + HIR + MIR + predict + LIR lowering pipeline without invoking a C compiler or emitter,
//! inspects the exact LIR operations and loop nesting structure, and reports ranked, actionable findings in human or
//! JSON format. Every finding is backed directly by a concrete LIR op or specialization budget fact.
use crate::diag::{self, Format};
use crate::hir::{self, BinOp, DeclId, GenKind};
use crate::lir::{LExc, LFunc, LOp, LTerm, LTy, LVal};
use crate::lir_opt::OOp;
use crate::units::{AuditFunc, AuditLir};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write as _;
use std::path::PathBuf;

/// Parsed CLI options for `tsn audit`.
#[derive(Clone)]
pub struct Opts {
    pub format: Format,
    /// Maximum number of findings to display (`0` = show all).
    pub top: usize,
    /// Include `node_modules/` and built-in runtime modules in findings.
    pub include_deps: bool,
    /// Analyze the entry as a library called through the generated C ABI.
    pub staticlib: bool,
    /// Include decisions of the temporary-storage checker.
    pub temps: bool,
    /// ANSI color in human output.
    pub color: bool,
    /// Target `<entry.ts | tsconfig.json | dir>`.
    pub target: String,
}

pub enum ParseResult {
    Help,
    Run(Opts),
}

pub const USAGE: &str = "\
usage: tsn audit [--staticlib] [--temps] [--format json|human] [--top N] [--all] [--include-deps] [--color auto|always|never] <entry.ts | tsconfig.json | dir>

Analyze compiled MIR/LIR/specialization facts (without invoking gcc) and report ranked,
actionable type-divergence and deoptimization diagnostics.

Options:
  --temps                Explain checked local slots and rejected temporary objects
  --staticlib            Analyze a .ts or .mts entry with its C ABI exports as roots
  --format json|human    Output format (default: human)
  --top N                Show at most N ranked findings; 0 = all (default: 30)
  --all                  Show all findings (alias for --top 0)
  --include-deps         Include node_modules/ and built-in runtime files
  --color auto|always|never  Colorize human output (default: auto)
  -h, --help             Show this help text

Exit codes: 0 = audit completed, 1 = compile/type error, 2 = CLI/config/internal error.";

impl Opts {
    pub fn parse(args: &[String]) -> Result<ParseResult, String> {
        let mut format = Format::Human;
        let mut top: usize = 30;
        let mut include_deps = false;
        let mut staticlib = false;
        let mut temps = false;
        let mut color: Option<bool> = None;
        let mut target: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            let a = args[i].as_str();
            if a == "-h" || a == "--help" {
                return Ok(ParseResult::Help);
            }
            if a == "--all" {
                top = 0;
                i += 1;
                continue;
            }
            if a == "--temps" {
                temps = true;
                i += 1;
                continue;
            }
            if a == "--staticlib" {
                staticlib = true;
                i += 1;
                continue;
            }
            if a == "--include-deps" {
                include_deps = true;
                i += 1;
                continue;
            }
            let (flag, eq_val) = match a.split_once('=') {
                Some((k, v)) if k.starts_with("--") => (k, Some(v)),
                _ => (a, None),
            };
            match flag {
                "--format" => {
                    let v = match eq_val {
                        Some(v) => v,
                        None => {
                            i += 1;
                            args.get(i).map(|s| s.as_str()).ok_or("tsn audit: --format requires a value (json|human)")?
                        }
                    };
                    format = match v {
                        "json" => Format::Json,
                        "human" => Format::Human,
                        other => return Err(format!("tsn audit: invalid --format `{other}` (expected `json` or `human`)")),
                    };
                }
                "--top" => {
                    let v = match eq_val {
                        Some(v) => v,
                        None => {
                            i += 1;
                            args.get(i).map(|s| s.as_str()).ok_or("tsn audit: --top requires a non-negative integer")?
                        }
                    };
                    top = v.parse::<usize>().map_err(|_| format!("tsn audit: invalid --top `{v}` (expected a non-negative integer)"))?;
                }
                "--color" => {
                    let v = match eq_val {
                        Some(v) => v,
                        None => {
                            i += 1;
                            args.get(i).map(|s| s.as_str()).ok_or("tsn audit: --color requires a value (auto|always|never)")?
                        }
                    };
                    color = match v {
                        "always" => Some(true),
                        "never" => Some(false),
                        "auto" => None,
                        other => return Err(format!("tsn audit: invalid --color `{other}` (expected `auto`, `always`, or `never`)")),
                    };
                }
                other if other.starts_with('-') => {
                    return Err(format!("tsn audit: unknown option `{other}`"));
                }
                other => {
                    if target.is_some() {
                        return Err(format!("tsn audit: unexpected extra argument `{other}`"));
                    }
                    target = Some(other.to_string());
                }
            }
            i += 1;
        }
        let target = target.ok_or_else(|| "tsn audit: missing input <entry.ts | tsconfig.json | dir>".to_string())?;
        if staticlib && !crate::embed::is_entry(&target) {
            return Err("tsn audit: --staticlib requires a .ts or .mts entry file".into());
        }
        let tty = std::io::IsTerminal::is_terminal(&std::io::stdout());
        let color = color.unwrap_or(tty && std::env::var_os("NO_COLOR").is_none()) && format == Format::Human;
        Ok(ParseResult::Run(Opts { format, top, include_deps, staticlib, temps, color, target }))
    }
}

/// Summary counters emitted at the top of the audit report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files_analyzed: usize,
    pub ts_files: usize,
    pub erased_js_files: usize,
    pub functions: usize,
    pub specialized_slots: usize,
    pub generic_prop_ops: usize,
    pub boxed_arith_in_loops: usize,
    pub float_in_int_loops: usize,
    pub dynamic_elem_in_loops: usize,
    pub hinted_clones: usize,
    pub hinted_clone_cap: usize,
    pub hinted_clone_insts_used: usize,
    pub hinted_clones_dropped: usize,
}

/// One concrete, actionable performance / type-divergence finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: &'static str,
    pub category: &'static str,
    pub in_loop: bool,
    pub loop_depth: u32,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub function: String,
    pub ir_op: String,
    pub message: String,
    pub why: String,
    pub suggestion: String,
    /// Number of merged LIR sites at this exact location/category (used for ranking).
    pub count: u32,
    /// Whether the enclosing function is called directly from a loop (used for ranking).
    pub loop_callee: bool,
    /// Absolute path on disk (when available) for source-frame rendering in human output.
    pub abs_path: Option<String>,
}

/// Complete audit report ready for formatting.
#[derive(Clone, Debug)]
pub struct AuditReport {
    pub summary: Summary,
    pub findings: Vec<Finding>,
    pub total_findings: usize,
    pub omitted: usize,
}

// ---------------------------------------------------------------------------------------------------------------------
// LIR CFG loop depth (Tarjan SCC decomposition, mirroring predict_hot.rs)

fn lir_edges(f: &LFunc) -> Vec<Vec<u32>> {
    let n = f.blocks.len() as u32;
    f.blocks
        .iter()
        .map(|b| {
            let mut out = Vec::new();
            let mut push = |t: u32| {
                if t < n && !out.contains(&t) {
                    out.push(t);
                }
            };
            match &b.term {
                LTerm::Jump(t, _) => push(*t),
                LTerm::Branch(_, a, _, c, _) => {
                    push(*a);
                    push(*c);
                }
                LTerm::Yield(_, r) | LTerm::Await(_, r) => push(*r),
                LTerm::Throw(_, LExc::To(h, _), _) => push(*h),
                LTerm::Return(_) | LTerm::Unreachable | LTerm::Throw(..) => {}
            }
            for i in &b.insts {
                if let LExc::To(h, _) = &i.exc {
                    push(*h);
                }
            }
            out
        })
        .collect()
}

/// Tarjan's strongly connected components (iterative-safe for moderate CFGs; matches `predict::sccs`).
fn sccs(n: usize, edges: &[Vec<u32>]) -> Vec<Vec<u32>> {
    struct State<'a> {
        edges: &'a [Vec<u32>],
        idx: u32,
        index: Vec<u32>,
        low: Vec<u32>,
        on_stack: Vec<bool>,
        stack: Vec<u32>,
        out: Vec<Vec<u32>>,
    }
    fn dfs(v: u32, s: &mut State) {
        let mut call_stack: Vec<(u32, usize)> = vec![(v, 0)];
        s.index[v as usize] = s.idx;
        s.low[v as usize] = s.idx;
        s.idx += 1;
        s.stack.push(v);
        s.on_stack[v as usize] = true;

        while let Some((u, ei)) = call_stack.last_mut() {
            let u = *u;
            if *ei < s.edges[u as usize].len() {
                let w = s.edges[u as usize][*ei];
                *ei += 1;
                if s.index[w as usize] == u32::MAX {
                    s.index[w as usize] = s.idx;
                    s.low[w as usize] = s.idx;
                    s.idx += 1;
                    s.stack.push(w);
                    s.on_stack[w as usize] = true;
                    call_stack.push((w, 0));
                } else if s.on_stack[w as usize] {
                    s.low[u as usize] = s.low[u as usize].min(s.index[w as usize]);
                }
            } else {
                if s.low[u as usize] == s.index[u as usize] {
                    let mut comp = Vec::new();
                    while let Some(w) = s.stack.pop() {
                        s.on_stack[w as usize] = false;
                        comp.push(w);
                        if w == u {
                            break;
                        }
                    }
                    s.out.push(comp);
                }
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    s.low[parent as usize] = s.low[parent as usize].min(s.low[u as usize]);
                }
            }
        }
    }
    let mut st = State {
        edges,
        idx: 0,
        index: vec![u32::MAX; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        out: Vec::new(),
    };
    for v in 0..n as u32 {
        if st.index[v as usize] == u32::MAX {
            dfs(v, &mut st);
        }
    }
    st.out
}

/// Compute natural loop nesting depth for each LIR block in `f`.
pub fn lir_loop_depth(f: &LFunc) -> Vec<u32> {
    let e = lir_edges(f);
    let mut depth = vec![0u32; e.len()];
    if e.is_empty() {
        return depth;
    }
    let mut work: Vec<Vec<u32>> = vec![(0..e.len() as u32).collect()];
    while let Some(nodes) = work.pop() {
        let ix: FxHashMap<u32, u32> = nodes.iter().enumerate().map(|(i, &x)| (x, i as u32)).collect();
        let sub: Vec<Vec<u32>> = nodes.iter().map(|&x| e[x as usize].iter().filter_map(|t| ix.get(t).copied()).collect()).collect();
        for c in sccs(sub.len(), &sub) {
            if c.len() == 1 && !sub[c[0] as usize].contains(&c[0]) {
                continue;
            }
            let mut inner: Vec<u32> = c.iter().map(|&x| nodes[x as usize]).collect();
            for &x in &inner {
                depth[x as usize] += 1;
            }
            inner.sort_unstable();
            inner.remove(0);
            if !inner.is_empty() && depth[inner[0] as usize] < 8 {
                work.push(inner);
            }
        }
    }
    depth
}

// ---------------------------------------------------------------------------------------------------------------------
// Float-taint analysis for distinguishing missed integer reduction from genuine fractional FP math

fn is_int_math_fn(name: &str) -> bool {
    matches!(
        name,
        "tsn2_floor" | "tsn2p_floor" | "tsn2_ceil" | "tsn2p_ceil" | "tsn2_trunc" | "tsn2p_trunc" | "tsn2_round" | "tsn2p_round" | "fabs" | "tsn2_abs" | "tsn2_imul"
    )
}

/// Identify LIR values that originate from genuine floating-point operations (fractional constants, `/`, `**`,
/// `Float32Array`/`Float64Array`, transcendental `Math.*`), constant `ConstF64` values, and direct field unboxes.
fn analyze_f64_origins(f: &LFunc) -> (FxHashSet<LVal>, FxHashSet<LVal>, FxHashSet<LVal>) {
    let mut const_f64 = FxHashSet::default();
    let mut unboxed_f64 = FxHashSet::default();
    let mut tainted = FxHashSet::default();

    for b in &f.blocks {
        for i in &b.insts {
            match &i.op {
                LOp::ConstF64(x) => {
                    const_f64.insert(i.dst);
                    if !x.is_finite() || x.fract() != 0.0 {
                        tainted.insert(i.dst);
                    }
                }
                LOp::Opt(OOp::Unbox(LTy::F64, _) | OOp::TyChk(LTy::F64, _, _)) => {
                    unboxed_f64.insert(i.dst);
                }
                LOp::F64Bin(BinOp::Div | BinOp::Exp, ..) => {
                    tainted.insert(i.dst);
                }
                LOp::Opt(OOp::TaGet(_, _, 7 | 8, _)) | LOp::Opt(OOp::DvGet { ek: 7 | 8, .. }) => {
                    tainted.insert(i.dst);
                }
                LOp::Opt(OOp::MathFn(name, _)) if !is_int_math_fn(name) => {
                    tainted.insert(i.dst);
                }
                _ => {}
            }
        }
    }

    // Propagate float taint through arithmetic ops and SSA block parameters to fixpoint.
    loop {
        let before = tainted.len();
        for b in &f.blocks {
            for i in &b.insts {
                if tainted.contains(&i.dst) {
                    continue;
                }
                let prop = match &i.op {
                    LOp::F64Bin(op, a, b) if !matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr) => {
                        tainted.contains(a) || tainted.contains(b)
                    }
                    LOp::F64Neg(a) | LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) => tainted.contains(a),
                    LOp::Opt(OOp::Unbox(LTy::F64, a))
                    | LOp::Opt(OOp::Conv(LTy::F64, LTy::F64, a))
                    | LOp::Opt(OOp::ToNumPrim(a)) => tainted.contains(a),
                    LOp::Opt(OOp::MathFn(name, a)) if matches!(*name, "fabs" | "tsn2_abs") => tainted.contains(a),
                    LOp::Opt(OOp::MathFn2(_, a, b)) => tainted.contains(a) || tainted.contains(b),
                    _ => false,
                };
                if prop {
                    tainted.insert(i.dst);
                }
            }
            let edges: Vec<(u32, &[LVal])> = match &b.term {
                LTerm::Jump(t, args) => vec![(*t, args.as_slice())],
                LTerm::Branch(_, t1, a1, t2, a2) => vec![(*t1, a1.as_slice()), (*t2, a2.as_slice())],
                _ => vec![],
            };
            for (t, args) in edges {
                if let Some(tb) = f.blocks.get(t as usize) {
                    for (idx, a) in args.iter().enumerate() {
                        if tainted.contains(a)
                            && let Some(&p) = tb.params.get(idx)
                        {
                            tainted.insert(p);
                        }
                    }
                }
            }
        }
        if tainted.len() == before {
            break;
        }
    }
    (tainted, const_f64, unboxed_f64)
}

// ---------------------------------------------------------------------------------------------------------------------
// Path classification & workspace erased-JS detection

fn is_builtin_path(path: &str) -> bool {
    path.starts_with("tsn:/lib/")
        || hir::lib_rel(path).is_some()
        || path.contains("/lib/node/")
        || path.starts_with("lib/node/")
}

fn is_node_modules_path(path: &str) -> bool {
    path.contains("/node_modules/") || path.starts_with("node_modules/")
}

fn is_ts_ext(path: &str) -> bool {
    [".ts", ".mts", ".cts", ".tsx"].iter().any(|e| path.ends_with(e))
}

fn is_js_ext(path: &str) -> bool {
    [".js", ".mjs", ".cjs"].iter().any(|e| path.ends_with(e))
}

/// Format a file path relative to `cwd` or `project_root` for crisp diagnostics.
pub fn format_path(path: &str, project_root: &str) -> String {
    if path.starts_with("tsn:/") {
        return path.to_string();
    }
    if let Ok(cwd) = std::env::current_dir() {
        let cwd_s = cwd.to_string_lossy();
        let prefix = if cwd_s.ends_with('/') { cwd_s.to_string() } else { format!("{cwd_s}/") };
        if let Some(rel) = path.strip_prefix(&prefix) {
            return rel.to_string();
        }
        if let Ok(canon_cwd) = std::fs::canonicalize(&cwd) {
            let cs = canon_cwd.to_string_lossy();
            let prefix = if cs.ends_with('/') { cs.to_string() } else { format!("{cs}/") };
            if let Some(rel) = path.strip_prefix(&prefix) {
                return rel.to_string();
            }
        }
    }
    if !project_root.is_empty() {
        let root_prefix = if project_root.ends_with('/') { project_root.to_string() } else { format!("{project_root}/") };
        if let Some(rel) = path.strip_prefix(&root_prefix) {
            return rel.to_string();
        }
        if let Ok(canon_root) = std::fs::canonicalize(project_root) {
            let rs = canon_root.to_string_lossy();
            let prefix = if rs.ends_with('/') { rs.to_string() } else { format!("{rs}/") };
            if let Some(rel) = path.strip_prefix(&prefix) {
                return rel.to_string();
            }
        }
    }
    diag::display_path(path)
}

/// Detect whether a compiled `.js`/`.mjs`/`.cjs` file has a sibling TypeScript source (`<stem>.ts` or `src/<rel>.ts`).
pub fn find_sibling_ts(js_path: &str) -> Option<PathBuf> {
    if !is_js_ext(js_path) || is_builtin_path(js_path) {
        return None;
    }
    let real = std::fs::canonicalize(js_path).unwrap_or_else(|_| PathBuf::from(js_path));
    let stem = real.file_stem()?.to_str()?;
    let parent = real.parent()?;

    // 1. Direct sibling: `foo.js` -> `foo.ts` / `foo.mts` / `foo.tsx`
    for ext in ["ts", "mts", "tsx"] {
        let cand = parent.join(format!("{stem}.{ext}"));
        if cand.is_file() {
            return Some(cand);
        }
    }

    // 2. Build output directory (`dist/`, `build/`, `out/`, `lib/`, `esm/`, `cjs/`, `mjs/`) with sibling `src/`
    const OUT_DIRS: &[&str] = &["dist", "build", "out", "lib", "esm", "cjs", "mjs"];
    let mut rel_parts: Vec<String> = Vec::new();
    let mut cur = parent;
    for _ in 0..5 {
        let Some(name) = cur.file_name().and_then(|n| n.to_str()) else { break };
        if name == "node_modules" {
            break;
        }
        if OUT_DIRS.contains(&name)
            && let Some(pkg_root) = cur.parent()
        {
            let src_dir = pkg_root.join("src");
            if src_dir.is_dir() {
                let mut target_dir = src_dir.clone();
                for part in rel_parts.iter().rev() {
                    target_dir.push(part);
                }
                for ext in ["ts", "mts", "tsx"] {
                    let cand = target_dir.join(format!("{stem}.{ext}"));
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
                // Fallback: package has `src/index.ts` alongside compiled `dist/*.js`
                for ext in ["ts", "mts"] {
                    let cand = src_dir.join(format!("index.{ext}"));
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
        rel_parts.push(name.to_string());
        let Some(up) = cur.parent() else { break };
        cur = up;
    }
    None
}

// ---------------------------------------------------------------------------------------------------------------------
// LIR instruction classification

fn is_boxed_arith_rt(name: &str) -> Option<&'static str> {
    Some(match name {
        "tsn2_sub_v" => "VSub",
        "tsn2_mul_v" => "VMul",
        "tsn2_div_v" => "VDiv",
        "tsn2_mod_v" => "VMod",
        "tsn2_exp_v" => "VExp",
        "tsn2_band_v" => "VBitAnd",
        "tsn2_bor_v" => "VBitOr",
        "tsn2_bxor_v" => "VBitXor",
        "tsn2_shl_v" => "VShl",
        "tsn2_shr_v" => "VShr",
        "tsn2_ushr_v" => "VUShr",
        "tsn2_neg_v" => "VNeg",
        "tsn2_bitnot_v" => "VBitNot",
        "tsn2_inc_v" => "VInc",
        "tsn2_dec_v" => "VDec",
        "tsn2_tonumeric" => "VToNumeric",
        _ => return None,
    })
}

fn vcmp_label(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Lt => "VLt",
        BinOp::Le => "VLe",
        BinOp::Gt => "VGt",
        BinOp::Ge => "VGe",
        _ => return None,
    })
}

fn f64_bin_label(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Add => "FAdd",
        BinOp::Sub => "FSub",
        BinOp::Mul => "FMul",
        BinOp::Mod => "FMod",
        BinOp::BitAnd => "FBitAnd",
        BinOp::BitOr => "FBitOr",
        BinOp::BitXor => "FBitXor",
        BinOp::Shl => "FShl",
        BinOp::Shr => "FShr",
        BinOp::UShr => "FUShr",
        _ => return None,
    })
}

fn f64_cmp_label(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Lt => "FLt",
        BinOp::Le => "FLe",
        BinOp::Gt => "FGt",
        BinOp::Ge => "FGe",
        _ => return None,
    })
}

fn is_dead_func(f: &LFunc) -> bool {
    f.blocks.len() == 1
        && f.blocks[0].insts.len() == 1
        && matches!(f.blocks[0].insts[0].op, LOp::Opt(OOp::Trap(..)))
}

fn display_fn_name(name: &str) -> &str {
    if name.is_empty() { "<anonymous>" } else { name }
}

fn resolve_loc<'a>(f: &'a LFunc, src: u32, mod_path: &'a str) -> (&'a str, u32, u32, &'a str) {
    let loc = if src != u32::MAX {
        f.locs.binary_search_by_key(&src, |l| l.off).ok().map(|idx| &f.locs[idx]).or_else(|| f.locs.iter().find(|l| l.off == src))
    } else {
        None
    };
    if let Some(l) = loc {
        let fn_name = l.inl.first().map(|fr| fr.name.as_str()).unwrap_or(f.name.as_str());
        return (&l.url, l.line, l.col, display_fn_name(fn_name));
    }
    if let Some(first) = f.locs.first() {
        return (&first.url, first.line, first.col, display_fn_name(f.name.as_str()));
    }
    (mod_path, 0, 0, display_fn_name(f.name.as_str()))
}

fn should_skip_path(path: &str, include_deps: bool) -> bool {
    if include_deps {
        return false;
    }
    is_builtin_path(path) || is_node_modules_path(path)
}

// ---------------------------------------------------------------------------------------------------------------------
// Deduplication, ranking, and analysis entry point

#[derive(Hash, PartialEq, Eq)]
struct GroupKey {
    file: String,
    line: u32,
    col: u32,
    function: String,
    category: &'static str,
}

struct Accumulator {
    map: FxHashMap<GroupKey, usize>,
    ops: Vec<Vec<String>>,
    findings: Vec<Finding>,
}

impl Accumulator {
    fn new() -> Self {
        Self { map: FxHashMap::default(), ops: Vec::new(), findings: Vec::new() }
    }

    fn push(&mut self, f: Finding) {
        let key = GroupKey {
            file: f.file.clone(),
            line: f.line,
            col: f.col,
            function: f.function.clone(),
            category: f.category,
        };
        if let Some(&idx) = self.map.get(&key) {
            let ex = &mut self.findings[idx];
            ex.count = ex.count.saturating_add(f.count);
            ex.loop_depth = ex.loop_depth.max(f.loop_depth);
            ex.in_loop |= f.in_loop;
            ex.loop_callee |= f.loop_callee;
            if !self.ops[idx].contains(&f.ir_op) {
                self.ops[idx].push(f.ir_op);
                ex.ir_op = self.ops[idx].join(" / ");
            }
        } else {
            let idx = self.findings.len();
            self.ops.push(vec![f.ir_op.clone()]);
            self.map.insert(key, idx);
            self.findings.push(f);
        }
    }

    fn into_ranked(mut self) -> Vec<Finding> {
        self.findings.sort_by(|a, b| {
            rank_score(b)
                .cmp(&rank_score(a))
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.col.cmp(&b.col))
                .then_with(|| a.code.cmp(b.code))
                .then_with(|| a.category.cmp(b.category))
                .then_with(|| a.function.cmp(&b.function))
                .then_with(|| a.ir_op.cmp(&b.ir_op))
                .then_with(|| a.message.cmp(&b.message))
        });
        self.findings
    }
}

fn category_weight(cat: &str) -> u64 {
    match cat {
        "boxed-arith" => 95,
        "dynamic-elem" => 85,
        "generic-prop" => 80,
        "dynamic-call" => 75,
        "loop-alloc" => 70,
        "loop-throw" => 65,
        "erased-js" => 60,
        "hinted-cap" => 55,
        "float-in-int-loop" => 50,
        _ => 40,
    }
}

/// Deterministic urgency score: deeper loops and dynamic `TsnV` deopts rank highest.
fn rank_score(f: &Finding) -> u64 {
    let base = if f.in_loop {
        1000 * (f.loop_depth.clamp(1, 6) as u64)
    } else if f.category == "erased-js" {
        650
    } else if f.category == "hinted-cap" {
        600
    } else if f.loop_callee {
        400
    } else {
        100
    };
    base + category_weight(f.category) + (f.count.min(50) as u64) * 5
}

/// Analyze compiled HIR modules and lowered LIR functions to produce an `AuditReport`.
pub fn analyze(mods: &[hir::Module], lir: &AuditLir, project_root: &str, opts: &Opts) -> AuditReport {
    let mut summary = Summary {
        hinted_clones: lir.hinted_clones,
        hinted_clone_cap: lir.rcon_stats.rcon_insts_budget + lir.rcon_stats.contract_two_insts_budget,
        hinted_clone_insts_used: lir.rcon_stats.rcon_insts_used + lir.rcon_stats.contract_two_insts_used,
        hinted_clones_dropped: lir.rcon_stats.rcon_dropped + lir.rcon_stats.contract_two_dropped,
        ..Default::default()
    };
    let mut acc = Accumulator::new();

    // 1. Module-level file accounting and Check 6 (erased `.js` workspace dependencies).
    let mut seen_paths: FxHashSet<String> = FxHashSet::default();
    for m in mods {
        if !seen_paths.insert(m.path.clone()) {
            continue;
        }
        let is_builtin = is_builtin_path(&m.url) || is_builtin_path(&m.path);
        let in_nm = is_node_modules_path(&m.path);
        let sibling_ts = if is_js_ext(&m.path) && !is_builtin { find_sibling_ts(&m.path) } else { None };
        let workspace_symlink = in_nm
            && std::fs::canonicalize(&m.path).ok().is_some_and(|p| !is_node_modules_path(&p.to_string_lossy()));

        if !is_builtin && (!in_nm || opts.include_deps || workspace_symlink) {
            summary.files_analyzed += 1;
            if is_ts_ext(&m.path) {
                summary.ts_files += 1;
            } else if is_js_ext(&m.path) {
                summary.erased_js_files += 1;
            }
        }

        if let Some(ts_path) = sibling_ts
            && (!in_nm || workspace_symlink || opts.include_deps)
        {
            let disp_js = format_path(&m.path, project_root);
            let disp_ts = format_path(&ts_path.to_string_lossy(), project_root);
            acc.push(Finding {
                code: "TSNP004",
                category: "erased-js",
                in_loop: false,
                loop_depth: 0,
                file: disp_js,
                line: 1,
                col: 1,
                function: "<module>".to_string(),
                ir_op: "ErasedJS".to_string(),
                message: format!("Compiled JavaScript file erases TypeScript types (sibling TS source: `{disp_ts}`)"),
                why: "Importing compiled `.js`/`.mjs` strips static TypeScript type annotations before `tsn` analyzes the module, causing dynamic `TsnV` fallback".to_string(),
                suggestion: format!("Point package/tsconfig imports at `{disp_ts}` (e.g. via `exports` custom condition or `paths`) so `tsn` compiles the TypeScript source directly"),
                count: 1,
                loop_callee: false,
                abs_path: Some(m.path.clone()),
            });
        }
    }

    // 2. Check 7: Receiver-contract clone budget pressure.
    if lir.rcon_stats.rcon_dropped > 0 || lir.rcon_stats.contract_two_dropped > 0 {
        let mut parts = Vec::new();
        let mut dropped_names: Vec<String> = Vec::new();
        if lir.rcon_stats.rcon_dropped > 0 {
            parts.push(format!(
                "rcon budget {}/{} MIR insts ({} candidates dropped)",
                lir.rcon_stats.rcon_insts_used, lir.rcon_stats.rcon_insts_budget, lir.rcon_stats.rcon_dropped
            ));
            dropped_names.extend(lir.rcon_stats.rcon_dropped_fns.iter().cloned());
        }
        if lir.rcon_stats.contract_two_dropped > 0 {
            parts.push(format!(
                "contract-two budget {}/{} MIR insts ({} candidates dropped)",
                lir.rcon_stats.contract_two_insts_used, lir.rcon_stats.contract_two_insts_budget, lir.rcon_stats.contract_two_dropped
            ));
            dropped_names.extend(lir.rcon_stats.contract_two_dropped_fns.iter().cloned());
        }
        dropped_names.sort();
        dropped_names.dedup();
        let sample = if dropped_names.is_empty() {
            String::new()
        } else {
            format!("; dropped: {}", dropped_names.iter().take(6).cloned().collect::<Vec<_>>().join(", "))
        };
        acc.push(Finding {
            code: "TSNP004",
            category: "hinted-cap",
            in_loop: false,
            loop_depth: 0,
            file: "<program>".to_string(),
            line: 0,
            col: 0,
            function: "<budget>".to_string(),
            ir_op: "CloneBudgetCap".to_string(),
            message: format!("Receiver-contract specialization hit clone budget: {}{sample}", parts.join("; ")),
            why: "Functions dropped by the clone budget fall back to generic inline-cache property dispatch instead of direct fixed-slot access".to_string(),
            suggestion: "Keep hot methods compact/monomorphic so fewer functions need receiver clones, or raise `TSN_V2_RCON_BUDGET` / `TSN_V2_CONTRACT_TWO_BUDGET`".to_string(),
            count: (lir.rcon_stats.rcon_dropped + lir.rcon_stats.contract_two_dropped) as u32,
            loop_callee: false,
            abs_path: None,
        });
    }

    // 3. Determine active functions: when an original function has a specialized `(hinted)` / receiver-contract clone,
    // audit the specialized clone (the actual hot path) rather than the cold generic fallback body.
    let cloned_origs: FxHashSet<DeclId> = lir.funcs.iter().filter_map(|af| af.clone_of).collect();

    let mut decisions = Vec::new();
    for af in &lir.funcs {
        if af.clone_of.is_none() && cloned_origs.contains(&af.lir.id) {
            continue;
        }
        let mod_path = mods.get(af.module).map(|m| m.path.as_str()).unwrap_or("");
        let mod_url = mods.get(af.module).map(|m| m.url.as_str()).unwrap_or(mod_path);
        if should_skip_path(mod_url, opts.include_deps) || should_skip_path(mod_path, opts.include_deps) {
            continue;
        }
        if is_dead_func(&af.lir) {
            continue;
        }
        if opts.temps && let Some(notes) = lir.temps.get(&af.lir.id) {
            for note in notes {
                let f = &af.lir;
                let (source, row, column, _) = resolve_loc(f, note.site, mod_path);
                let (file, line, col, _) = resolve_loc(f, note.at, mod_path);
                if should_skip_path(source, opts.include_deps) || should_skip_path(file, opts.include_deps) { continue; }
                let object = format!("{:?} at {}:{row}:{column}", note.kind, format_path(source, project_root));
                let (category, message, why, suggestion) = match note.reason {
                    Some(reason) => ("temp-retained", format!("Kept {object} in `{}`", f.name), reason,
                        "Keep the allocation when identity or sharing matters. Only direct, fixed, in-bounds slot uses qualify."),
                    None if note.kind == crate::mir_temps::Kind::Getter =>
                        ("temp-elided", format!("Moved {object} into the C frame of `{}`", f.name),
                        "A synchronous direct callee only invokes this getter. Its captured value is unchanged.",
                        "No source change needed."),
                    None if note.kind == crate::mir_temps::Kind::BorrowArray =>
                        ("temp-elided", format!("Moved {object} into the C frame of `{}`", f.name),
                        "Every direct reader is synchronous and only accesses the length or dense elements.",
                        "No source change needed."),
                    None if matches!(note.kind, crate::mir_temps::Kind::PartialArray | crate::mir_temps::Kind::PartialRecord) =>
                        ("temp-guarded", format!("Delayed {object} in `{}` until a path needs it", f.name),
                        "Fixed own reads can use the initial values until an operation needs the real object. Later reads use that same object.",
                        "No source change needed."),
                    None if note.kind == crate::mir_temps::Kind::LocalSet =>
                        ("temp-guarded", format!("Kept {object} local in `{}` until a second distinct key", f.name),
                        "Only built-in has and discarded add calls use this Set. A second distinct key creates an ordinary table.",
                        "No source change needed."),
                    None if note.kind == crate::mir_temps::Kind::GuardedArray =>
                        ("temp-guarded", format!("Borrowed {object} conditionally in `{}`", f.name),
                        "Only the checked reader borrows this array. Other methods receive a fresh heap copy.",
                        "No source change needed."),
                    None if note.kind == crate::mir_temps::Kind::IterArray =>
                        ("temp-elided", format!("Moved {object} into the C frame of `{}`", f.name),
                        "Only a frame-local iterator reads this array. This optimization applies to the C backend.",
                        "No source change needed."),
                    None => ("temp-elided", format!("Replaced {object} with local slots in `{}`", f.name),
                        "All reference uses were checked after inlining. Every slot is initialized on each execution.",
                        "No source change needed."),
                };
                decisions.push(Finding {
                    code: "TSNP005", category, file: format_path(file, project_root), line, col,
                    function: f.name.clone(), ir_op: format!("{:?}", note.kind), message,
                    why: why.into(), suggestion: suggestion.into(), count: 1,
                    in_loop: note.depth > 0, loop_depth: note.depth, loop_callee: f.loop_callee,
                    abs_path: (!file.starts_with("tsn:/")).then(|| file.to_string()),
                });
            }
        }
        summary.functions += 1;
        audit_func(af, mod_path, project_root, opts, &mut summary, &mut acc);
    }

    // Distinct inlined copies can lead to different decisions on one source line.
    acc.findings.extend(decisions);
    let mut ranked = acc.into_ranked();
    let total_findings = ranked.len();
    let omitted = if opts.top > 0 && ranked.len() > opts.top {
        ranked.truncate(opts.top);
        total_findings - ranked.len()
    } else {
        0
    };
    AuditReport { summary, findings: ranked, total_findings, omitted }
}

fn audit_func(
    af: &AuditFunc,
    mod_path: &str,
    project_root: &str,
    opts: &Opts,
    summary: &mut Summary,
    acc: &mut Accumulator,
) {
    let f = &af.lir;
    let strs = &af.strs;
    let depths = lir_loop_depth(f);
    let (float_tainted, const_f64, unboxed_f64) = analyze_f64_origins(f);

    // Generator / async generator function check (TSNP001, category `loop-alloc`)
    if matches!(f.gk, GenKind::Generator | GenKind::AsyncGen) {
        let (raw_file, line, col, fn_name) = resolve_loc(f, u32::MAX, mod_path);
        if !should_skip_path(raw_file, opts.include_deps) {
            let kind_str = if f.gk == GenKind::AsyncGen { "async function*" } else { "function*" };
            acc.push(Finding {
                code: "TSNP001",
                category: "loop-alloc",
                in_loop: false,
                loop_depth: 0,
                file: format_path(raw_file, project_root),
                line,
                col,
                function: fn_name.to_string(),
                ir_op: if f.gk == GenKind::AsyncGen { "AsyncGenerator" } else { "Generator" }.to_string(),
                message: format!("Generator `{kind_str}` allocates a heap state-machine frame and iterator result per yield"),
                why: "Generators suspend execution onto a heap-allocated state frame and allocate `{ value, done }` objects across yields".to_string(),
                suggestion: "Replace hot generator iteration with an indexed loop, callback, or explicit cursor class when throughput matters".to_string(),
                count: 1,
                loop_callee: f.loop_callee,
                abs_path: (!raw_file.starts_with("tsn:/")).then(|| raw_file.to_string()),
            });
        }
    }

    let key_str = |k: u32| strs.list.get(k as usize).map(|s| s.as_str()).unwrap_or("?");

    for (bi, b) in f.blocks.iter().enumerate() {
        let depth = depths.get(bi).copied().unwrap_or(0);
        let in_loop = depth >= 1;

        for inst in &b.insts {
            // Specialized slot / length counters for summary
            match &inst.op {
                LOp::Opt(
                    OOp::LoadSlot(..)
                    | OOp::StoreSlot(..)
                    | OOp::LocalGet(..)
                    | OOp::LocalSet(..)
                    | OOp::InstGet { .. }
                    | OOp::InstSet { .. }
                    | OOp::InstDef { .. }
                    | OOp::ArrLen(..)
                    | OOp::TaLen(..)
                    | OOp::StrLen(..)
                    | OOp::GetGuard(..)
                    | OOp::SetGuard(..),
                ) => {
                    summary.specialized_slots += 1;
                }
                _ => {}
            }

            let (raw_file, line, col, fn_name) = resolve_loc(f, inst.src, mod_path);
            if should_skip_path(raw_file, opts.include_deps) {
                continue;
            }
            let disp_file = format_path(raw_file, project_root);
            let abs_path = (!raw_file.starts_with("tsn:/")).then(|| raw_file.to_string());

            // Check 1: Boxed dynamic `TsnV` arithmetic / bitwise / comparison inside loops
            if in_loop {
                let boxed_op: Option<&'static str> = match &inst.op {
                    LOp::VAdd(..) => Some("VAdd"),
                    LOp::VCmp(op, ..) => vcmp_label(*op),
                    LOp::Rt(name, _) => is_boxed_arith_rt(name),
                    LOp::ToNumMixV(_) => Some("ToNumMixV"),
                    _ => None,
                };
                if let Some(op_name) = boxed_op {
                    summary.boxed_arith_in_loops += 1;
                    acc.push(Finding {
                        code: "TSNP002",
                        category: "boxed-arith",
                        in_loop: true,
                        loop_depth: depth,
                        file: disp_file,
                        line,
                        col,
                        function: fn_name.to_string(),
                        ir_op: op_name.to_string(),
                        message: "Boxed dynamic arithmetic/comparison inside loop (operand not proven `number`)".to_string(),
                        why: "Static type remained dynamic (`TsnV`) instead of unboxed `int64`/`double`, requiring runtime tag checks and boxing".to_string(),
                        suggestion: "Narrow or annotate loop operands/parameters to `number` (eliminate `any` / `number | undefined` before entering the loop)".to_string(),
                        count: 1,
                        loop_callee: f.loop_callee,
                        abs_path,
                    });
                    continue;
                }
            }

            // Check 1b: Integer-reduction miss (`float-in-int-loop`) inside loops
            if in_loop {
                let float_miss: Option<(&'static str, &'static str)> = match &inst.op {
                    LOp::Opt(OOp::ArrGetD(..)) => Some(("ArrGetD", "Floating-point array index inside loop (index not proven integer)")),
                    LOp::Opt(OOp::ArrSetD(..)) => Some(("ArrSetD", "Floating-point array store index inside loop (index not proven integer)")),
                    LOp::Opt(OOp::ArrGetDN(..)) => Some(("ArrGetDN", "Floating-point array index inside loop (index not proven integer)")),
                    LOp::Opt(OOp::ArrGetShr(..)) => Some(("ArrGetShr", "Floating-point array index inside loop (index not proven integer)")),
                    LOp::F64Bin(op @ (BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr), ..) => {
                        f64_bin_label(*op).map(|l| (l, "Floating-point bitwise operation inside loop (missed `int32`/`int64` reduction)"))
                    }
                    LOp::F64BitNot(_) => Some(("FBitNot", "Floating-point bitwise NOT inside loop (missed `int32` reduction)")),
                    LOp::Opt(OOp::ToI32(LTy::F64, x)) if !const_f64.contains(x) && !unboxed_f64.contains(x) && !float_tainted.contains(x) => {
                        Some(("ToI32(F64)", "Float-to-int32 conversion inside loop (operand stayed `double` instead of `int64`/`int32`)"))
                    }
                    LOp::Opt(OOp::Conv(LTy::F64, LTy::I32 | LTy::I64, x)) if !const_f64.contains(x) && !unboxed_f64.contains(x) && !float_tainted.contains(x) => {
                        Some(("FToI", "Float-to-integer conversion inside loop (operand stayed `double` instead of `int64`)"))
                    }
                    LOp::F64Cmp(op, a, b) if !float_tainted.contains(a) && !float_tainted.contains(b) => {
                        f64_cmp_label(*op).map(|l| (l, "Floating-point loop comparison (counter/bound stayed `double` instead of `int64`)"))
                    }
                    LOp::F64Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Mod), a, b)
                        if !float_tainted.contains(a) && !float_tainted.contains(b) =>
                    {
                        f64_bin_label(*op).map(|l| (l, "Floating-point arithmetic inside integer-like loop (stayed `double` instead of `int64`)"))
                    }
                    LOp::F64Neg(a) if !float_tainted.contains(a) => {
                        Some(("FNeg", "Floating-point negation inside integer-like loop (stayed `double` instead of `int64`)"))
                    }
                    _ => None,
                };
                if let Some((op_name, msg)) = float_miss {
                    summary.float_in_int_loops += 1;
                    acc.push(Finding {
                        code: "TSNP002",
                        category: "float-in-int-loop",
                        in_loop: true,
                        loop_depth: depth,
                        file: disp_file,
                        line,
                        col,
                        function: fn_name.to_string(),
                        ir_op: op_name.to_string(),
                        message: msg.to_string(),
                        why: "Range analysis could not prove integer bounds, keeping unboxed `double` (`F64`) ops/conversions instead of `int64` (`IntBin`/`IntCmp`/`ArrGet`)".to_string(),
                        suggestion: "Bound loops by `arr.length`, validate integer parameters with `Number.isInteger(...)`, use `Int32Array`/`Uint8Array`, or use `Math.imul`".to_string(),
                        count: 1,
                        loop_callee: f.loop_callee,
                        abs_path,
                    });
                    continue;
                }
            }

            // Check 3: Dynamic element / `.length` access inside loops
            if in_loop {
                match &inst.op {
                    LOp::GetElemV(..) => {
                        summary.dynamic_elem_in_loops += 1;
                        acc.push(Finding {
                            code: "TSNP002",
                            category: "dynamic-elem",
                            in_loop: true,
                            loop_depth: depth,
                            file: disp_file,
                            line,
                            col,
                            function: fn_name.to_string(),
                            ir_op: "GetElemV".to_string(),
                            message: "Dynamic element load `o[k]` inside loop (container/index not specialized)".to_string(),
                            why: "Did not lower to direct `TaGet`/`ArrGet`/`StrCharCode`; executes generic tagged `[[Get]]` lookup per iteration".to_string(),
                            suggestion: "Narrow container to a single concrete `Uint8Array`/`Int32Array`/`Float64Array`/`T[]` (avoid `Uint8Array | number[]` unions) and use an integer index".to_string(),
                            count: 1,
                            loop_callee: f.loop_callee,
                            abs_path,
                        });
                        continue;
                    }
                    LOp::SetElemV(..) => {
                        summary.dynamic_elem_in_loops += 1;
                        acc.push(Finding {
                            code: "TSNP002",
                            category: "dynamic-elem",
                            in_loop: true,
                            loop_depth: depth,
                            file: disp_file,
                            line,
                            col,
                            function: fn_name.to_string(),
                            ir_op: "SetElemV".to_string(),
                            message: "Dynamic element store `o[k] = v` inside loop (container/index not specialized)".to_string(),
                            why: "Did not lower to direct `TaSet`/`ArrSet`; executes generic tagged `[[Set]]` per iteration".to_string(),
                            suggestion: "Narrow container to a single concrete `Uint8Array`/`Int32Array`/`Float64Array`/`T[]` and use an integer index".to_string(),
                            count: 1,
                            loop_callee: f.loop_callee,
                            abs_path,
                        });
                        continue;
                    }
                    LOp::GetIC(_, _, k) | LOp::Opt(OOp::GetM(_, _, k)) if key_str(*k) == "length" => {
                        let ir_op = if matches!(inst.op, LOp::GetIC(..)) { "GetIC(.length)" } else { "GetM(.length)" };
                        summary.dynamic_elem_in_loops += 1;
                        acc.push(Finding {
                            code: "TSNP002",
                            category: "dynamic-elem",
                            in_loop: true,
                            loop_depth: depth,
                            file: disp_file,
                            line,
                            col,
                            function: fn_name.to_string(),
                            ir_op: ir_op.to_string(),
                            message: "Dynamic `.length` access inside loop (container not proven array/string/typed-array)".to_string(),
                            why: "Did not lower to `ArrLen`/`StrLen`; performs inline-cache property lookup on every iteration".to_string(),
                            suggestion: "Narrow the container type to a concrete `Uint8Array`/`Int32Array`/`string`/`T[]` instead of `ArrayLike`/`any`/unions".to_string(),
                            count: 1,
                            loop_callee: f.loop_callee,
                            abs_path,
                        });
                        continue;
                    }
                    _ => {}
                }
            }

            // Check 2: Generic property access / polymorphic shape (`GetIC` / `SetIC` / `OOp::GetM`)
            match &inst.op {
                LOp::GetIC(_, _, k) | LOp::Opt(OOp::GetM(_, _, k)) => {
                    let prop = key_str(*k);
                    if matches!(inst.op, LOp::Opt(OOp::GetM(..))) && matches!(prop, "length" | "byteLength") {
                        continue;
                    }
                    let ir_op = if matches!(inst.op, LOp::GetIC(..)) {
                        format!("GetIC(.{prop})")
                    } else {
                        format!("GetM(.{prop})")
                    };
                    summary.generic_prop_ops += 1;
                    if in_loop || f.loop_callee || !f.is_init {
                        acc.push(Finding {
                            code: "TSNP002",
                            category: "generic-prop",
                            in_loop,
                            loop_depth: depth,
                            file: disp_file,
                            line,
                            col,
                            function: fn_name.to_string(),
                            ir_op,
                            message: format!(
                                "Generic property load `.{prop}`{} (receiver shape not monomorphic)",
                                if in_loop { " inside loop" } else if f.loop_callee { " in loop-called function" } else { "" }
                            ),
                            why: "Did not lower to a fixed inline slot (`LoadSlot`/`InstGet`); receiver wasn't proven single-shape, or accesses a dynamic dictionary/runtime enum".to_string(),
                            suggestion: "Give the receiver a single concrete class/interface shape with fixed fields (or replace runtime `enum` with `const enum` / literal union)".to_string(),
                            count: 1,
                            loop_callee: f.loop_callee,
                            abs_path,
                        });
                    }
                    continue;
                }
                LOp::SetIC(_, _, k, _) => {
                    summary.generic_prop_ops += 1;
                    if in_loop || f.loop_callee || !f.is_init {
                        let prop = key_str(*k);
                        acc.push(Finding {
                            code: "TSNP002",
                            category: "generic-prop",
                            in_loop,
                            loop_depth: depth,
                            file: disp_file,
                            line,
                            col,
                            function: fn_name.to_string(),
                            ir_op: format!("SetIC(.{prop})"),
                            message: format!(
                                "Generic property store `.{prop}`{} (receiver shape not monomorphic)",
                                if in_loop { " inside loop" } else if f.loop_callee { " in loop-called function" } else { "" }
                            ),
                            why: "Did not lower to a fixed inline slot (`StoreSlot`/`InstSet`); receiver wasn't proven single-shape or properties are added dynamically".to_string(),
                            suggestion: "Initialize all fields consistently in the constructor/literal and type the receiver as a single concrete class/interface".to_string(),
                            count: 1,
                            loop_callee: f.loop_callee,
                            abs_path,
                        });
                    }
                    continue;
                }
                _ => {}
            }

            // Check 4: Dynamic / indirect calls inside loops
            if in_loop {
                let dyn_call: Option<(String, String)> = match &inst.op {
                    LOp::Call(..) => Some(("Call".to_string(), "Dynamic/indirect function call inside loop".to_string())),
                    LOp::CallMethodIC(_, _, k, _) => {
                        let m = key_str(*k);
                        Some((format!("CallMethodIC(.{m})"), format!("Dynamic method call `.{m}()` through inline cache inside loop")))
                    }
                    LOp::CallMethodElem(..) => Some(("CallMethodElem".to_string(), "Computed dynamic method call `o[k]()` inside loop".to_string())),
                    LOp::Opt(OOp::CallM(_, _, k, _)) => {
                        let m = key_str(*k);
                        Some((format!("CallM(.{m})"), format!("Indirect prototype-IC method call `.{m}()` inside loop")))
                    }
                    LOp::Opt(OOp::CallMF(_, _, k, _)) => {
                        let m = key_str(*k);
                        Some((format!("CallMF(.{m})"), format!("Indirect dynamic method call `.{m}()` inside loop")))
                    }
                    _ => None,
                };
                if let Some((ir_op, msg)) = dyn_call {
                    acc.push(Finding {
                        code: "TSNP003",
                        category: "dynamic-call",
                        in_loop: true,
                        loop_depth: depth,
                        file: disp_file,
                        line,
                        col,
                        function: fn_name.to_string(),
                        ir_op,
                        message: msg,
                        why: "Callee could not be resolved to a direct known target, preventing direct entry calling and inlining".to_string(),
                        suggestion: "Narrow the receiver to a concrete class or pass a statically typed function directly".to_string(),
                        count: 1,
                        loop_callee: f.loop_callee,
                        abs_path,
                    });
                    continue;
                }
            }

            // Check 5: Loop-internal heap allocations
            if in_loop {
                let alloc: Option<(&'static str, &'static str)> = match &inst.op {
                    LOp::NewObj(..) => Some(("NewObj", "Heap object literal allocation inside loop")),
                    LOp::Opt(OOp::NewLit(_, _, _, None, _)) => Some(("NewLit", "Escaping heap object literal allocation inside loop")),
                    LOp::NewArr(..) => Some(("NewArr", "Heap array allocation inside loop")),
                    LOp::Opt(OOp::NewArrF(..)) => Some(("NewArrF", "Heap numeric array allocation inside loop")),
                    LOp::MakeClosure(..) => Some(("MakeClosure", "Heap closure allocation inside loop")),
                    LOp::Construct(..) => Some(("Construct", "Heap `new` object allocation inside loop")),
                    LOp::Opt(OOp::NewInst { stk: None, .. }) => Some(("NewInst", "Escaping heap class instance allocation inside loop")),
                    _ => None,
                };
                if let Some((ir_op, msg)) = alloc {
                    acc.push(Finding {
                        code: "TSNP001",
                        category: "loop-alloc",
                        in_loop: true,
                        loop_depth: depth,
                        file: disp_file,
                        line,
                        col,
                        function: fn_name.to_string(),
                        ir_op: ir_op.to_string(),
                        message: msg.to_string(),
                        why: "Allocation could not be scalar-replaced or stack-allocated and allocates on the GC heap on every loop iteration".to_string(),
                        suggestion: "Hoist and reuse the object/array/closure outside the loop, or keep fields in local scalars".to_string(),
                        count: 1,
                        loop_callee: f.loop_callee,
                        abs_path,
                    });
                }
            }
        }

        // Check 5b: Hot exceptions (`throw`) inside loops
        if in_loop
            && let LTerm::Throw(_, _, off) = &b.term
            && *off != u32::MAX
        {
            let (raw_file, line, col, fn_name) = resolve_loc(f, *off, mod_path);
            if !should_skip_path(raw_file, opts.include_deps) {
                acc.push(Finding {
                    code: "TSNP001",
                    category: "loop-throw",
                    in_loop: true,
                    loop_depth: depth,
                    file: format_path(raw_file, project_root),
                    line,
                    col,
                    function: fn_name.to_string(),
                    ir_op: "Throw".to_string(),
                    message: "Exception `throw` inside loop".to_string(),
                    why: "Throwing inside a loop inhibits optimization and incurs exception unwinding/stack-capture overhead when reached".to_string(),
                    suggestion: "Validate preconditions before entering the loop or return a sentinel/error code on the hot path".to_string(),
                    count: 1,
                    loop_callee: f.loop_callee,
                    abs_path: (!raw_file.starts_with("tsn:/")).then(|| raw_file.to_string()),
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Rendering (JSON & Human)

impl AuditReport {
    /// Deterministic JSON output matching schema version 1.
    pub fn to_json(&self) -> String {
        let s = &self.summary;
        let mut o = String::with_capacity(512 + self.findings.len() * 256);
        let _ = writeln!(o, "{{");
        let _ = writeln!(o, "  \"version\": 1,");
        let _ = writeln!(o, "  \"summary\": {{");
        let _ = writeln!(o, "    \"files_analyzed\": {},", s.files_analyzed);
        let _ = writeln!(o, "    \"ts_files\": {},", s.ts_files);
        let _ = writeln!(o, "    \"erased_js_files\": {},", s.erased_js_files);
        let _ = writeln!(o, "    \"functions\": {},", s.functions);
        let _ = writeln!(o, "    \"specialized_slots\": {},", s.specialized_slots);
        let _ = writeln!(o, "    \"generic_prop_ops\": {},", s.generic_prop_ops);
        let _ = writeln!(o, "    \"boxed_arith_in_loops\": {},", s.boxed_arith_in_loops);
        let _ = writeln!(o, "    \"float_in_int_loops\": {},", s.float_in_int_loops);
        let _ = writeln!(o, "    \"dynamic_elem_in_loops\": {},", s.dynamic_elem_in_loops);
        let _ = writeln!(o, "    \"hinted_clones\": {},", s.hinted_clones);
        let _ = writeln!(o, "    \"hinted_clone_cap\": {},", s.hinted_clone_cap);
        let _ = writeln!(o, "    \"hinted_clone_insts_used\": {},", s.hinted_clone_insts_used);
        let _ = writeln!(o, "    \"hinted_clones_dropped\": {}", s.hinted_clones_dropped);
        let _ = writeln!(o, "  }},");
        if self.findings.is_empty() {
            let _ = writeln!(o, "  \"findings\": [],");
        } else {
            let _ = writeln!(o, "  \"findings\": [");
            for (idx, f) in self.findings.iter().enumerate() {
                let comma = if idx + 1 < self.findings.len() { "," } else { "" };
                let _ = writeln!(o, "    {{");
                let _ = writeln!(o, "      \"code\": {},", diag::json_str(f.code));
                let _ = writeln!(o, "      \"category\": {},", diag::json_str(f.category));
                let _ = writeln!(o, "      \"in_loop\": {},", f.in_loop);
                let _ = writeln!(o, "      \"loop_depth\": {},", f.loop_depth);
                let _ = writeln!(o, "      \"file\": {},", diag::json_str(&f.file));
                let _ = writeln!(o, "      \"line\": {},", f.line);
                let _ = writeln!(o, "      \"col\": {},", f.col);
                let _ = writeln!(o, "      \"function\": {},", diag::json_str(&f.function));
                let _ = writeln!(o, "      \"ir_op\": {},", diag::json_str(&f.ir_op));
                let _ = writeln!(o, "      \"message\": {},", diag::json_str(&f.message));
                let _ = writeln!(o, "      \"why\": {},", diag::json_str(&f.why));
                let _ = writeln!(o, "      \"suggestion\": {}", diag::json_str(&f.suggestion));
                let _ = writeln!(o, "    }}{comma}");
            }
            let _ = writeln!(o, "  ],");
        }
        let _ = writeln!(o, "  \"total_findings\": {},", self.total_findings);
        let _ = writeln!(o, "  \"omitted\": {}", self.omitted);
        let _ = writeln!(o, "}}");
        o
    }

    /// Clean, ranked human-readable output for terminals.
    pub fn to_human(&self, color: bool) -> String {
        let paint = |code: &str, text: &str| -> String {
            if color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() }
        };
        let s = &self.summary;
        let mut o = String::new();
        let _ = writeln!(o, "{}", paint("1;36", "tsn audit summary:"));
        let _ = writeln!(
            o,
            "  files: {} analyzed ({} .ts, {} erased .js) | functions: {}",
            s.files_analyzed, s.ts_files, s.erased_js_files, s.functions
        );
        let _ = writeln!(
            o,
            "  property ops: {} specialized slots, {} generic IC",
            s.specialized_slots, s.generic_prop_ops
        );
        let _ = writeln!(
            o,
            "  hot loops: {} boxed-arith, {} dynamic-elem, {} float-in-int-loop",
            s.boxed_arith_in_loops, s.dynamic_elem_in_loops, s.float_in_int_loops
        );
        let _ = writeln!(
            o,
            "  clones: {} hinted ({}/{} MIR insts, {} dropped by budget)",
            s.hinted_clones, s.hinted_clone_insts_used, s.hinted_clone_cap, s.hinted_clones_dropped
        );

        if self.findings.is_empty() {
            let _ = writeln!(o, "\n{}", paint("1;32", "tsn audit: no performance issues found."));
            return o;
        }

        let _ = writeln!(
            o,
            "\n{} (showing {} of {}):",
            paint("1", "Top findings"),
            self.findings.len(),
            self.total_findings
        );

        let mut file_cache: FxHashMap<String, Option<Vec<String>>> = FxHashMap::default();
        for (idx, f) in self.findings.iter().enumerate() {
            let tag_color = if f.in_loop && matches!(f.category, "boxed-arith" | "dynamic-elem" | "generic-prop" | "dynamic-call") {
                "1;31"
            } else if f.in_loop || matches!(f.category, "erased-js" | "hinted-cap") {
                "1;33"
            } else {
                "1;36"
            };
            let loc = if f.line > 0 { format!("{}:{}:{}", f.file, f.line, f.col) } else { f.file.clone() };
            let loop_badge = if f.in_loop {
                format!(" (loop depth {})", f.loop_depth)
            } else if f.loop_callee {
                " (loop-called)".to_string()
            } else {
                String::new()
            };
            let count_badge = if f.count > 1 { format!(" [x{}]", f.count) } else { String::new() };
            let _ = writeln!(
                o,
                "\n{} {} {}{} {} in {}",
                paint("1", &format!("[#{}]", idx + 1)),
                paint(tag_color, &format!("{} [{}]", f.code, f.category)),
                paint("1;34", &loc),
                loop_badge,
                paint("2", &format!("({})", f.ir_op)),
                paint("1", &format!("`{}`{count_badge}", f.function))
            );
            if f.line > 0
                && let Some(abs) = &f.abs_path
            {
                let lines = file_cache
                    .entry(abs.clone())
                    .or_insert_with(|| std::fs::read_to_string(abs).ok().map(|t| t.lines().map(str::to_string).collect()));
                if let Some(lines) = lines.as_ref()
                    && let Some(src_line) = lines.get((f.line - 1) as usize)
                {
                    let display_line = src_line.replace('\t', "    ");
                    let ln = f.line.to_string();
                    let pad = " ".repeat(ln.len());
                    let _ = writeln!(o, "  {} {}", paint("1;34", &format!("{ln} |")), display_line);
                    if f.col > 0 {
                        let caret_pad: usize = src_line
                            .chars()
                            .take((f.col - 1) as usize)
                            .map(|c| if c == '\t' { 4 } else { 1 })
                            .sum();
                        let _ = writeln!(o, "  {} {}{}", paint("1;34", &format!("{pad} |")), " ".repeat(caret_pad), paint(tag_color, "^"));
                    }
                }
            }
            let _ = writeln!(o, "  msg: {}", f.message);
            let _ = writeln!(o, "  why: {}", f.why);
            let _ = writeln!(o, "  fix: {}", f.suggestion);
        }

        if self.omitted > 0 {
            let _ = writeln!(
                o,
                "\n... {} more findings not shown (pass --all or --top 0 to list all)",
                self.omitted
            );
        }
        o
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Unit tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lir::{LBlock, LInst, Strings};
    use crate::mir::Loc;
    use crate::predict::Shape;
    use crate::predict::rcon::BudgetStats;

    fn mk_loc(off: u32, url: &str, line: u32, col: u32) -> Loc {
        Loc { off, url: url.to_string(), line, col, text: hir::LineText::new(""), callee: String::new(), inl: Vec::new() }
    }

    fn mk_func(id: u64, name: &str, blocks: Vec<LBlock>, tys: Vec<LTy>, locs: Vec<Loc>) -> LFunc {
        LFunc {
            nsites: 0,
            ncaptures: 0,
            id: DeclId(id),
            name: name.to_string(),
            nparams: 0,
            blocks,
            tys,
            is_init: false,
            once: false,
            loop_callee: false,
            kind: hir::FnKind::Normal,
            rest: false,
            rest_local: false,
            inst_hint: 0,
            length: 0,
            ptys: vec![],
            rty: LTy::V,
            locals: vec![],
            shapes: vec![],
            mods: vec![],
            hint: None,
            rcon: None,
            gk: GenKind::None,
            locs,
        }
    }

    fn inst(dst: LVal, op: LOp, src: u32) -> LInst {
        LInst { dst, op, exc: LExc::None, src }
    }

    fn default_opts() -> Opts {
        Opts { format: Format::Human, top: 30, include_deps: false, staticlib: false, temps: false, color: false, target: "app.ts".into() }
    }

    fn mk_mod(path: &str) -> hir::Module {
        hir::Module { path: path.to_string(), url: path.to_string(), ..Default::default() }
    }

    #[test]
    fn cli_parse_flags_and_errors() {
        let args: Vec<String> = ["--format", "json", "--top", "10", "--include-deps", "src/main.ts"].iter().map(|s| s.to_string()).collect();
        let ParseResult::Run(o) = Opts::parse(&args).unwrap() else { panic!("expected Run") };
        assert!(o.format == Format::Json);
        assert_eq!(o.top, 10);
        assert!(o.include_deps);
        assert!(!o.staticlib);
        assert_eq!(o.target, "src/main.ts");

        let all_args: Vec<String> = ["--all", "tsconfig.json"].iter().map(|s| s.to_string()).collect();
        let ParseResult::Run(o2) = Opts::parse(&all_args).unwrap() else { panic!("expected Run") };
        assert_eq!(o2.top, 0);

        let help_args: Vec<String> = ["--help"].iter().map(|s| s.to_string()).collect();
        assert!(matches!(Opts::parse(&help_args).unwrap(), ParseResult::Help));

        let bad_fmt: Vec<String> = ["--format", "xml", "a.ts"].iter().map(|s| s.to_string()).collect();
        assert!(Opts::parse(&bad_fmt).is_err());

        let missing: Vec<String> = ["--format", "json"].iter().map(|s| s.to_string()).collect();
        assert!(Opts::parse(&missing).is_err());
    }

    #[test]
    fn staticlib_requires_an_entry() {
        for entry in ["api.ts", "api.mts"] {
            let args = ["--staticlib".into(), "--format=json".into(), entry.into()];
            let ParseResult::Run(o) = Opts::parse(&args).unwrap() else { panic!("expected Run") };
            assert!(o.staticlib && o.format == Format::Json);
            assert_eq!(o.target, entry);
        }
        for input in ["api.js", "api.d.ts", "api.d.mts", "tsconfig.json", "."] {
            assert!(Opts::parse(&["--staticlib".into(), input.into()]).is_err());
        }
    }

    #[test]
    fn loop_depth_nested_and_diamond() {
        // b0 -> b1 (outer header) -> b2 (inner header) -> b2 (self-loop), b2 -> b3 -> b1 (outer backedge), b1 -> b4 (exit)
        let f = mk_func(
            1,
            "nested",
            vec![
                LBlock { params: vec![], insts: vec![], term: LTerm::Jump(1, vec![]) },
                LBlock { params: vec![], insts: vec![], term: LTerm::Branch(0, 2, vec![], 4, vec![]) },
                LBlock { params: vec![], insts: vec![], term: LTerm::Branch(0, 2, vec![], 3, vec![]) },
                LBlock { params: vec![], insts: vec![], term: LTerm::Jump(1, vec![]) },
                LBlock { params: vec![], insts: vec![], term: LTerm::Return(0) },
            ],
            vec![LTy::Bool],
            vec![],
        );
        assert_eq!(lir_loop_depth(&f), vec![0, 1, 2, 1, 0]);
    }

    #[test]
    fn detects_boxed_arith_and_zero_fp_on_unboxed_int() {
        let mut strs = Strings::default();
        let _ = strs.intern("x");
        // Block 1 is a loop: VAdd (boxed) + IntBin (unboxed)
        let f = mk_func(
            2,
            "hotSum",
            vec![
                LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0), 10), inst(1, LOp::Param(1), 10)], term: LTerm::Jump(1, vec![]) },
                LBlock {
                    params: vec![],
                    insts: vec![
                        inst(2, LOp::VAdd(0, 1), 20),
                        inst(3, LOp::Opt(OOp::IntBin(BinOp::Add, 0, 1)), 30),
                        inst(4, LOp::VCmp(BinOp::StrictEq, 0, 1), 40), // StrictEq is NOT boxed-arith
                    ],
                    term: LTerm::Branch(4, 1, vec![], 2, vec![]),
                },
                LBlock { params: vec![], insts: vec![], term: LTerm::Return(2) },
            ],
            vec![LTy::V, LTy::V, LTy::V, LTy::I64, LTy::Bool],
            vec![mk_loc(10, "/proj/a.ts", 1, 1), mk_loc(20, "/proj/a.ts", 4, 12), mk_loc(30, "/proj/a.ts", 5, 12), mk_loc(40, "/proj/a.ts", 6, 12)],
        );
        let mods = vec![mk_mod("/proj/a.ts")];
        let lir = AuditLir { temps: Default::default(), funcs: vec![AuditFunc { lir: f, strs, module: 0, clone_of: None }], hinted_clones: 0, rcon_stats: BudgetStats::default() };
        let rep = analyze(&mods, &lir, "/proj", &default_opts());
        assert_eq!(rep.summary.boxed_arith_in_loops, 1);
        assert_eq!(rep.summary.float_in_int_loops, 0);
        assert_eq!(rep.findings.len(), 1);
        assert_eq!(rep.findings[0].category, "boxed-arith");
        assert_eq!(rep.findings[0].code, "TSNP002");
        assert_eq!(rep.findings[0].file, "a.ts");
        assert_eq!(rep.findings[0].line, 4);
        assert_eq!(rep.findings[0].col, 12);
    }

    #[test]
    fn detects_float_in_int_loop_and_ignores_genuine_fp() {
        // Loop with F64Cmp(Lt, i, n) + F64Bin(Add, i, 1.0) + genuine fractional F64Bin(Mul, x, 0.5)
        let f = mk_func(
            3,
            "floatCounter",
            vec![
                LBlock {
                    params: vec![],
                    insts: vec![
                        inst(0, LOp::Param(0), 10),         // n: F64
                        inst(1, LOp::ConstF64(1.0), 10),    // integer const
                        inst(2, LOp::ConstF64(0.5), 10),    // fractional const (genuine FP)
                        inst(3, LOp::ConstF64(0.0), 10),    // i0
                    ],
                    term: LTerm::Jump(1, vec![3]),
                },
                LBlock {
                    params: vec![4],
                    insts: vec![
                        inst(5, LOp::F64Cmp(BinOp::Lt, 4, 0), 20),       // missed int cmp
                        inst(6, LOp::F64Bin(BinOp::Add, 4, 1), 30),      // missed int add
                        inst(7, LOp::F64Bin(BinOp::Mul, 4, 2), 40),      // genuine fractional multiply -> NOT flagged
                        inst(8, LOp::Opt(OOp::Conv(LTy::F64, LTy::I64, 1)), 50), // ConstF64 conv -> NOT flagged
                    ],
                    term: LTerm::Branch(5, 1, vec![6], 2, vec![]),
                },
                LBlock { params: vec![], insts: vec![], term: LTerm::Return(4) },
            ],
            vec![LTy::F64, LTy::F64, LTy::F64, LTy::F64, LTy::F64, LTy::Bool, LTy::F64, LTy::F64, LTy::I64],
            vec![
                mk_loc(10, "/proj/loop.ts", 1, 1),
                mk_loc(20, "/proj/loop.ts", 3, 18),
                mk_loc(30, "/proj/loop.ts", 3, 28),
                mk_loc(40, "/proj/loop.ts", 4, 12),
                mk_loc(50, "/proj/loop.ts", 5, 12),
            ],
        );
        let mods = vec![mk_mod("/proj/loop.ts")];
        let lir = AuditLir { temps: Default::default(), funcs: vec![AuditFunc { lir: f, strs: Strings::default(), module: 0, clone_of: None }], hinted_clones: 0, rcon_stats: BudgetStats::default() };
        let rep = analyze(&mods, &lir, "/proj", &default_opts());
        assert_eq!(rep.summary.float_in_int_loops, 2);
        assert_eq!(rep.findings.len(), 2);
        assert!(rep.findings.iter().all(|x| x.category == "float-in-int-loop"));
        assert!(rep.findings.iter().all(|x| x.line == 3));
    }

    #[test]
    fn prefers_specialized_clone_over_generic_fallback() {
        let mut s_orig = Strings::default();
        let k_orig = s_orig.intern("x");
        // Original generic fallback has GetIC(.x); specialized clone has LoadSlot (0 findings!).
        let orig = mk_func(
            10,
            "readX",
            vec![LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0), 1), inst(1, LOp::GetIC(0, 0, k_orig), 2)], term: LTerm::Return(1) }],
            vec![LTy::V, LTy::V],
            vec![mk_loc(1, "/proj/m.ts", 1, 1), mk_loc(2, "/proj/m.ts", 2, 10)],
        );
        let sh = Shape { cap: 2, keys: vec!["x".into()] };
        let clone = mk_func(
            11,
            "readX",
            vec![LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0), 1), inst(1, LOp::Opt(OOp::LoadSlot(0, 0, sh)), 2)], term: LTerm::Return(1) }],
            vec![LTy::V, LTy::V],
            vec![mk_loc(1, "/proj/m.ts", 1, 1), mk_loc(2, "/proj/m.ts", 2, 10)],
        );
        let mods = vec![mk_mod("/proj/m.ts")];
        let lir = AuditLir {
            temps: Default::default(),
            funcs: vec![
                AuditFunc { lir: orig, strs: s_orig, module: 0, clone_of: None },
                AuditFunc { lir: clone, strs: Strings::default(), module: 0, clone_of: Some(DeclId(10)) },
            ],
            hinted_clones: 1,
            rcon_stats: BudgetStats { rcon_clones: 1, rcon_insts_used: 12, rcon_insts_budget: 700, contract_two_insts_budget: 4000, ..Default::default() },
        };
        let rep = analyze(&mods, &lir, "/proj", &default_opts());
        assert_eq!(rep.summary.functions, 1);
        assert_eq!(rep.summary.specialized_slots, 1);
        assert_eq!(rep.summary.generic_prop_ops, 0);
        assert!(rep.findings.is_empty());
    }

    #[test]
    fn reports_budget_cap_and_valid_json() {
        let mods = vec![mk_mod("/proj/app.ts")];
        let lir = AuditLir {
            temps: Default::default(),
            funcs: vec![],
            hinted_clones: 12,
            rcon_stats: BudgetStats {
                rcon_clones: 12,
                rcon_insts_used: 695,
                rcon_insts_budget: 700,
                rcon_dropped: 2,
                rcon_dropped_fns: vec!["hotA".into(), "hotB".into()],
                contract_two_insts_budget: 4000,
                ..Default::default()
            },
        };
        let rep = analyze(&mods, &lir, "/proj", &default_opts());
        assert_eq!(rep.summary.hinted_clones, 12);
        assert_eq!(rep.summary.hinted_clone_cap, 4700);
        assert_eq!(rep.summary.hinted_clones_dropped, 2);
        assert_eq!(rep.findings.len(), 1);
        assert_eq!(rep.findings[0].category, "hinted-cap");
        assert_eq!(rep.findings[0].code, "TSNP004");

        let json = rep.to_json();
        assert!(json.contains("\"version\": 1"));
        assert!(json.contains("\"float_in_int_loops\": 0"));
        assert!(json.contains("\"category\": \"hinted-cap\""));
        assert!(json.contains("hotA, hotB"));
    }

    #[test]
    fn detects_erased_js_with_sibling_ts() {
        let tmp = std::env::temp_dir().join(format!("tsn_audit_erased_js_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("dist")).unwrap();
        std::fs::create_dir_all(tmp.join("src")).unwrap();
        let js_file = tmp.join("dist/util.js");
        let ts_file = tmp.join("src/util.ts");
        std::fs::write(&js_file, "export function add(a, b) { return a + b; }\n").unwrap();
        std::fs::write(&ts_file, "export function add(a: number, b: number): number { return a + b; }\n").unwrap();

        let found = find_sibling_ts(&js_file.to_string_lossy());
        assert!(found.is_some());
        assert_eq!(std::fs::canonicalize(found.unwrap()).unwrap(), std::fs::canonicalize(&ts_file).unwrap());

        let mods = vec![mk_mod(&js_file.to_string_lossy())];
        let lir = AuditLir { temps: Default::default(), funcs: vec![], hinted_clones: 0, rcon_stats: BudgetStats::default() };
        let rep = analyze(&mods, &lir, &tmp.to_string_lossy(), &default_opts());
        assert_eq!(rep.summary.erased_js_files, 1);
        assert_eq!(rep.findings.len(), 1);
        assert_eq!(rep.findings[0].category, "erased-js");
        assert_eq!(rep.findings[0].code, "TSNP004");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_dynamic_elem_call_alloc_and_throw_in_loop() {
        let mut strs = Strings::default();
        let k_len = strs.intern("length");
        let k_run = strs.intern("run");
        let f = mk_func(
            20,
            "kitchenSink",
            vec![
                LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0), 1), inst(1, LOp::Param(1), 1)], term: LTerm::Jump(1, vec![]) },
                LBlock {
                    params: vec![],
                    insts: vec![
                        inst(2, LOp::GetElemV(0, 1), 10),
                        inst(3, LOp::GetIC(0, 0, k_len), 20),
                        inst(4, LOp::CallMethodIC(1, 0, k_run, vec![]), 30),
                        inst(5, LOp::NewArr(vec![2]), 40),
                        inst(6, LOp::Opt(OOp::NewArrStk(vec![2], 0, 4)), 50), // stack-allocated -> NOT flagged
                        inst(7, LOp::ConstBool(true), 50),
                    ],
                    term: LTerm::Branch(7, 1, vec![], 2, vec![]),
                },
                LBlock { params: vec![], insts: vec![], term: LTerm::Throw(2, LExc::Ret, 60) }, // outside loop -> NOT flagged
            ],
            vec![LTy::V, LTy::V, LTy::V, LTy::V, LTy::V, LTy::V, LTy::V, LTy::Bool],
            vec![
                mk_loc(1, "/proj/k.ts", 1, 1),
                mk_loc(10, "/proj/k.ts", 3, 10),
                mk_loc(20, "/proj/k.ts", 4, 10),
                mk_loc(30, "/proj/k.ts", 5, 10),
                mk_loc(40, "/proj/k.ts", 6, 10),
                mk_loc(50, "/proj/k.ts", 7, 10),
                mk_loc(60, "/proj/k.ts", 9, 5),
            ],
        );
        let mods = vec![mk_mod("/proj/k.ts")];
        let lir = AuditLir { temps: Default::default(), funcs: vec![AuditFunc { lir: f, strs, module: 0, clone_of: None }], hinted_clones: 0, rcon_stats: BudgetStats::default() };
        let rep = analyze(&mods, &lir, "/proj", &default_opts());
        assert_eq!(rep.summary.dynamic_elem_in_loops, 2); // GetElemV + GetIC(.length)
        assert_eq!(rep.summary.generic_prop_ops, 0);      // loop .length not double-counted
        let cats: Vec<&str> = rep.findings.iter().map(|x| x.category).collect();
        assert_eq!(cats, vec!["dynamic-elem", "dynamic-elem", "dynamic-call", "loop-alloc"]);
    }

    #[test]
    fn detects_polymorphic_getm_and_loop_length_but_ignores_hoisted_length() {
        let mut strs = Strings::default();
        let k_len = strs.intern("length");
        let k_val = strs.intern("val");
        let f = mk_func(
            21,
            "polyLoop",
            vec![
                LBlock {
                    params: vec![],
                    insts: vec![
                        inst(0, LOp::Param(0), 1),
                        inst(1, LOp::Opt(OOp::GetM(0, 0, k_len)), 2), // hoisted .length outside loop -> NOT flagged
                    ],
                    term: LTerm::Jump(1, vec![]),
                },
                LBlock {
                    params: vec![],
                    insts: vec![
                        inst(2, LOp::Opt(OOp::GetM(1, 0, k_len)), 10), // .length inside loop -> dynamic-elem
                        inst(3, LOp::Opt(OOp::GetM(2, 0, k_val)), 20), // polymorphic .val inside loop -> generic-prop
                        inst(4, LOp::ConstBool(true), 20),
                    ],
                    term: LTerm::Branch(4, 1, vec![], 2, vec![]),
                },
                LBlock { params: vec![], insts: vec![], term: LTerm::Return(3) },
            ],
            vec![LTy::V, LTy::V, LTy::V, LTy::V, LTy::Bool],
            vec![
                mk_loc(1, "/proj/p.ts", 1, 1),
                mk_loc(2, "/proj/p.ts", 2, 10),
                mk_loc(10, "/proj/p.ts", 3, 18),
                mk_loc(20, "/proj/p.ts", 4, 12),
            ],
        );
        let mods = vec![mk_mod("/proj/p.ts")];
        let lir = AuditLir { temps: Default::default(), funcs: vec![AuditFunc { lir: f, strs, module: 0, clone_of: None }], hinted_clones: 0, rcon_stats: BudgetStats::default() };
        let rep = analyze(&mods, &lir, "/proj", &default_opts());
        assert_eq!(rep.summary.dynamic_elem_in_loops, 1);
        assert_eq!(rep.summary.generic_prop_ops, 1);
        let cats: Vec<&str> = rep.findings.iter().map(|x| x.category).collect();
        assert_eq!(cats, vec!["dynamic-elem", "generic-prop"]);
        assert_eq!(rep.findings[1].ir_op, "GetM(.val)");
    }
}
