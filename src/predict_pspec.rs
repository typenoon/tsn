//! Parameter specialization by declared and inferred kinds (docs/REPORT-v2int.md): a function a loop may run, whose
//! parameters are annotated with primitive types (`c: number`, `s: string`) or are given int32 values at every call the
//! program shows (`isWhitespace(this.buffer.charCodeAt(i))`), gets a clone compiled with those parameter facts — the AGO
//! hint clones' mechanism (predict.rs `hinted_finish`, emit_c.rs `hint_entry`): the function's entry tests the arguments'
//! kinds once and calls the clone; any other argument (a declaration that lies, an unknown caller) runs the original body,
//! which is compiled as before. Nothing is trusted: the annotation and the inference only choose what the entry tests.
//!
//! Which functions: `select` (a gain inside the function's own loops, at least `pspec_min` percent per cloned instruction).
//! `TSN_V2_PSPEC`: `off`, `decl` (annotations), `int` (inferred int32 only), `on` (both; the default). `TSN_V2_PSPEC_MAX`:
//! the largest function (MIR instructions) cloned. `TSN_V2_PSPEC_COUNT=1` (build time; in TSN_V2_OPT: `pspec=…`, `pspec_max=…`, `pspec_count`): each such entry counts its
//! specialized / generic runs (printed at exit with TSN2_HINT_STATS=1, like the hint clones).
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mode {
    pub decl: bool,
    pub int: bool,
}

/// a setting from its variable, else from `<name>=` in TSN_V2_OPT (the A/B tools pass that through)
fn setting(var: &str, name: &str) -> Option<String> {
    std::env::var(var).ok().or_else(|| {
        let opt = std::env::var("TSN_V2_OPT").unwrap_or_default();
        opt.split(',').map(str::trim).find_map(|t| if t == name { Some("1".to_string()) } else { t.strip_prefix(name).and_then(|x| x.strip_prefix('=')).map(str::to_string) })
    })
}

/// `v2int=off` (TSN_V2_OPT, or TSN_V2_INT=off): everything of docs/REPORT-v2int.md off at once (the A of its A/B tables)
pub fn all_off() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_INT", "v2int").is_some_and(|v| v == "off"))
}

pub fn mode() -> Mode {
    static M: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *M.get_or_init(|| if all_off() { Mode { decl: false, int: false } } else { match setting("TSN_V2_PSPEC", "pspec").as_deref() {
        Some("off" | "0") => Mode { decl: false, int: false },
        Some("decl") => Mode { decl: true, int: false },
        Some("int") => Mode { decl: false, int: true },
        _ => Mode { decl: true, int: true },
    } })
}

/// `strelem=off` (TSN_V2_OPT): no IPred::StrElem / one-unit-string facts for `s[i]`; `tynarrow=off`: no `typeof` branch
/// narrowing in the solve (A/B switches of docs/REPORT-v2int.md; both default on)
pub fn strelem() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| !all_off() && setting("TSN_V2_STRELEM", "strelem").is_none_or(|v| v != "off"))
}
pub fn tynarrow() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| !all_off() && setting("TSN_V2_TYNARROW", "tynarrow").is_none_or(|v| v != "off"))
}

/// Where `Math.floor / ceil / trunc / round` of a number is the inline form (rt/tsn2_lib.h tsn2p_floor ...: 60 to 110
/// bytes, no call) and not a call of the runtime's function: `mathinl=loop` (TSN_V2_OPT, or TSN_V2_MATHINL): inside loops
/// only (the default: pi's .text -8 kB against master; `warm` +42 kB); `hot`: also anywhere in a function a loop calls
/// directly; `warm`: anywhere in a function a loop may run; `all`: everywhere. (docs/REPORT-v2num.md)
/// `mathinl=small`: as `hot`, and anywhere in a function a loop may run with at most this many MIR instructions
/// (`mathinl_n=<n>` in TSN_V2_OPT; default 40)
pub fn mathinl_small() -> usize {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_MATHINL_N", "mathinl_n").and_then(|v| v.parse().ok()).unwrap_or(40))
}
pub fn mathinl() -> u8 {
    static M: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *M.get_or_init(|| match setting("TSN_V2_MATHINL", "mathinl").as_deref() {
        Some("hot") => 1,
        Some("warm") => 2,
        Some("all") => 3,
        Some("small") => 4,
        _ => 0,
    })
}

/// `o[i]` / `o.length` of a receiver that may be a string or an array, both inline (rt/tsn2_elem.h tsn2p_get_elema2 ...):
/// `dual=off` (TSN_V2_OPT, or TSN_V2_DUAL; the default: `loop` made pi's .text +538 kB): not at all (0); `loop` (1): in the
/// blocks a loop runs; `hot` (2): also anywhere in a function a loop calls directly (emit_c_cold.rs)
pub fn dual() -> u8 {
    static M: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *M.get_or_init(|| match setting("TSN_V2_DUAL", "dual").as_deref() {
        Some("loop") => 1,
        Some("hot") => 2,
        _ => 0,
    })
}
/// `dualk=len` / `dualk=elem` (TSN_V2_OPT): with dual on, only the `o.length` (1) / only the `o[i]` (2) sites take the dual
/// form (0, the default: both)
pub fn dualk() -> u8 {
    static M: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *M.get_or_init(|| match setting("TSN_V2_DUALK", "dualk").as_deref() {
        Some("len") => 1,
        Some("elem") => 2,
        _ => 0,
    })
}
/// `mathint=off` (TSN_V2_OPT, or TSN_V2_MATHINT=off): no integer results of Math functions (predict_natives.rs math_int)
pub fn mathint() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| !all_off() && mode().int && setting("TSN_V2_MATHINT", "mathint").is_none_or(|v| v != "off"))
}
/// and back: the inline form of the runtime's function, where the function's heat allows it (driver.rs compile_fn)
pub fn math_inline(f: &'static str) -> Option<&'static str> {
    Some(match f {
        "tsn2_floor" => "tsn2p_floor",
        "tsn2_ceil" => "tsn2p_ceil",
        "tsn2_trunc" => "tsn2p_trunc",
        "tsn2_round" => "tsn2p_round",
        _ => return None,
    })
}

pub fn count() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_COUNT", "pspec_count").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// TSN_V2_PSPEC_WHY=1: each candidate function's kinds on stderr
fn why() -> bool {
    static W: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *W.get_or_init(|| std::env::var("TSN_V2_PSPEC_WHY").is_ok_and(|v| v == "1"))
}

fn max_insts() -> usize {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_MAX", "pspec_max").and_then(|v| v.parse().ok()).unwrap_or(3000))
}

/// The parameter kinds to specialize each function for (P_* bits; `P_I32`: a number whose value is an int32), functions
/// without a hint clone only. Only parameters whose fact the kind narrows.
pub(super) fn kinds(g: &G, declared: &BTreeMap<DeclId, Vec<u8>>, hinted: &dyn Fn(DeclId) -> bool) -> Vec<(u32, Vec<u8>)> {
    let m = mode();
    if !m.decl && !m.int {
        return Vec::new();
    }
    // (with what an unknown call in a loop may run: `this._scan(...)` reaches the escaped functions)
    let strict = setting("TSN_V2_PSPEC_HOT", "pspec_hot").is_some_and(|v| v == "strict");
    let (hot, ints) = rayon::join(
        || super::hot::repeated(g, !strict),
        || if m.int { int_params(g) } else { Vec::new() },
    );
    let mut out = Vec::new();
    for (fi, f) in g.funcs.iter().enumerate() {
        if f.nparams == 0
            || f.rest
            || f.is_init
            || is_gen(f)
            || !matches!(f.kind, FnKind::Normal | FnKind::Arrow | FnKind::Method)
            || hinted(f.id)
            || !hot.contains(&f.id)
            || reach::never_called(g, fi as u32)
            || f.blocks.iter().map(|b| b.insts.len()).sum::<usize>() > max_insts()
        {
            continue;
        }
        let decl = declared.get(&f.id).filter(|_| m.decl);
        let mut ks = vec![0u8; f.nparams as usize];
        for (i, k) in ks.iter_mut().enumerate() {
            let d = decl.and_then(|d| d.get(i)).copied().unwrap_or(0);
            let int = ints.get(fi).and_then(|v| v.get(i)).copied().unwrap_or(false);
            *k = if int && (d == 0 || d == P_NUM) { P_I32 } else { d };
        }
        if why() {
            eprintln!("pspec {}: {:?} (declared {:?}, int {:?})", f.name, ks, decl, ints.get(fi));
        }
        if ks.iter().any(|&k| k != 0) {
            out.push((fi as u32, ks));
        }
    }
    out
}

/// What the clone `c` gains over the original `o` (None: nothing a clone is made for): (loop-weighted gain, the function's
/// MIR instructions, the part of the gain inside the function's own loops). A gain is a value with a better representation
/// (1), or an instruction with a specialized operation (`op_weight`, 4: `s.charCodeAt(i)` as an inline read instead of a
/// call through the method cache saves several times what an unboxed value does); inside a loop it counts 4 times per
/// loop level, up to 3 levels.
pub(super) fn pays(f: &mir::Func, o: &FuncPred, c: &FuncPred, lc: bool) -> Option<(usize, usize, usize)> {
    let n: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
    let depth = super::hot::loop_depth(f);
    let mut better = 0usize;
    let mut looped = 0usize;
    let (mut raw, mut inloop) = (0usize, 0usize);
    let mut by_depth = [0usize; 4];
    let mut ops = 0usize;
    for (bi, b) in f.blocks.iter().enumerate() {
        let d = depth.get(bi).copied().unwrap_or(0);
        let w = 1usize << (2 * d.min(3));
        let before = better;
        for i in &b.insts {
            let v = i.dst as usize;
            let (ro, rc) = (o.reps.get(v).copied().unwrap_or(Rep::V), c.reps.get(v).copied().unwrap_or(Rep::V));
            let op = c.insts.get(&i.dst).is_some_and(|p| o.insts.get(&i.dst) != Some(p));
            if op {
                // (a specialized operation — a native called directly, an inline read — saves a call through a cache)
                better += w * op_weight();
                if d > 0 {
                    ops += w;
                }
            } else if (ro == Rep::V && rc != Rep::V) || (ro == Rep::F64 && matches!(rc, Rep::I32 | Rep::I64)) {
                better += w;
            }
        }
        if d > 0 {
            looped += better - before;
            raw += (better - before) / w;
            by_depth[(d as usize).min(3)] += (better - before) / w;
            inloop += b.insts.len();
        }
    }
    // a function a loop calls (predict_hot.rs loop_callees: a tokenizer's state function, a scorer called per document): every
    // call is an iteration of the caller's loop, so a gain anywhere in its body is a gain per iteration (`pspec_lc=off`: only its
    // own loops count, as before)
    // (`pspec_lcmin=P`: the least gain per 100 instructions of such a clone, above `pspec_min`: pi's .text)
    if lc && looped == 0 && lc_on() && better * 100 >= n * lc_min() {
        looped = better;
    }
    let ok = better >= 2 && better * min_ratio() >= n && (looped >= 4 || n <= TINY);
    if why() {
        eprintln!("pspec pays {}: {better} of {n} (in loops {looped}; raw {raw} of {inloop}, lc {}, d {}/{}/{}, ops {ops}): {}", f.name, lc as u8, by_depth[1], by_depth[2], by_depth[3], if ok { "candidate" } else { "not cloned" });
    }
    ok.then_some((better, n, looped))
}

/// Largest function (MIR instructions) that is a candidate without a gain in a loop of its own (kept only with `pspec_tiny=on`).
const TINY: usize = 12;

/// Which clones to keep (None: not a declared / int32 clone: kept). The rule is about the function alone, the same for
/// every program (docs/REPORT-v2int.md "Which clones"):
/// - the typed parameters pay inside a loop of the function itself (`looped` > 0): the clone's cost is the whole body once,
///   its gain is per iteration. A loop-free body gains a few instructions per call: not cloned, unless a loop calls it
///   (`pays`, `pspec_lc`: then its whole gain is per iteration of that loop);
/// - the loop-weighted gain per instruction of the clone is at least `pspec_min` percent (`min_pct`).
/// `pspec_budget=N` (measurements): besides, at most N instructions per program, the best ratios first.
pub(super) fn select(pays: &[Option<(usize, usize, usize)>]) -> Vec<bool> {
    let mut keep: Vec<bool> = pays.iter().map(|p| p.is_none()).collect();
    let min = min_pct();
    let mut order: Vec<usize> = (0..pays.len())
        .filter(|&k| pays[k].is_some_and(|(_, n, looped)| if looped == 0 { tiny() } else { looped * 100 >= n * min }))
        .collect();
    // (the best gain per instruction first; ties: the smaller first, then the original order)
    order.sort_by(|&a, &b| {
        let (_, na, la) = pays[a].unwrap();
        let (_, nb, lb) = pays[b].unwrap();
        (lb * na).cmp(&(la * nb)).then(na.cmp(&nb)).then(a.cmp(&b))
    });
    let budget = budget();
    let mut used = 0usize;
    for k in order {
        let n = pays[k].unwrap().1;
        if budget.is_none_or(|b| used + n <= b) {
            used += n;
            keep[k] = true;
        }
    }
    if why() {
        eprintln!("pspec keep: {used} instructions, {} of {} candidates (min {min} %)", keep.iter().zip(pays).filter(|(k, p)| **k && p.is_some()).count(), pays.iter().filter(|p| p.is_some()).count());
    }
    keep
}

fn budget() -> Option<usize> {
    static M: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_BUDGET", "pspec_budget").and_then(|v| v.parse().ok()))
}

/// `pspec_min=P`: the least loop-weighted gain per 100 instructions of the clone (see `select`)
fn min_pct() -> usize {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_MIN", "pspec_min").and_then(|v| v.parse().ok()).unwrap_or(MIN_PCT))
}
/// 15, with a specialized operation counted 4 times (`op_weight`): fuse.js's myersSearch (19 %) is in, and pi
/// (tools/pi/tsconfig.tsn-cli.json) gets the bounded clone set from 2026-12-09 (104 clones, 6300 instructions, about 37
/// bytes of .text each: +124 KB against `v2int=off`; the threshold that does not grow pi was 38 % with every gain counted
/// once). docs/REPORT-v2int.md R2.1 has the table.
const MIN_PCT: usize = 15;

/// `pspec_tiny=on`: loop-free functions of at most TINY instructions are cloned too (off by default)
fn lc_min() -> usize {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_LCMIN", "pspec_lcmin").and_then(|v| v.parse().ok()).unwrap_or(25))
}

fn lc_on() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_LC", "pspec_lc").is_none_or(|v| v != "off"))
}

fn tiny() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_TINY", "pspec_tiny").is_some_and(|v| v == "on"))
}

/// `pspec_opw=N`: what a specialized operation counts against a better representation (see `pays`)
fn op_weight() -> usize {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_OPW", "pspec_opw").and_then(|v| v.parse().ok()).unwrap_or(4))
}

fn min_ratio() -> usize {
    static M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *M.get_or_init(|| setting("TSN_V2_PSPEC_RATIO", "pspec_ratio").and_then(|v| v.parse().ok()).unwrap_or(16))
}

/// The fact a parameter has in the clone: `orig` narrowed to the kinds (None: the kinds do not narrow it, or contradict it).
pub(super) fn narrow(orig: &AV, k: u8) -> Option<AV> {
    if k == P_I32 {
        if !orig.top && (orig.prim & P_NUM == 0 || (orig.only_num() && orig.num.is_i32())) {
            return None;
        }
        let r = if !orig.top && orig.num.int { Range::meet(orig.num, Range::I32) } else { Range::I32 };
        return Some(AV::num(r));
    }
    let n = if orig.top { AV::prim(k) } else { AV { prim: orig.prim & k, num: orig.num, ..AV::default() } };
    (n.prim != 0 && n != *orig).then_some(n)
}

/// Per function, per parameter: every call the program shows passes an int32 source (an int32 constant, `|` `&` `^` `<<`
/// `>>` `~`, `charCodeAt` / `codePointAt`, `.length`, `+ - *` of such, a parameter that is itself one, a block parameter all
/// of whose inputs are), and there is at least one such call. A prediction only: the clone's entry tests it.
fn int_params(g: &G) -> Vec<Vec<bool>> {
    let nf = g.funcs.len();
    let mut named: FxHashMap<&str, Vec<u32>> = FxHashMap::default();
    for (i, f) in g.funcs.iter().enumerate() {
        if !f.name.is_empty() {
            named.entry(f.name.as_str()).or_default().push(i as u32);
        }
    }
    // the calls: (caller, callee, arguments)
    let mut calls: Vec<(u32, u32, &[ValId])> = Vec::new();
    for (fi, f) in g.funcs.iter().enumerate() {
        let vals = &g.vals[fi];
        let closures = |v: &AV| v.objs.iter().filter_map(|&s| if let SiteKind::Closure(t) = g.sites[s as usize] { Some(t) } else { None }).collect::<Vec<u32>>();
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            match &i.op {
                Op::CallDirect(d, a) => {
                    if let Some(&t) = g.fidx.get(d) {
                        calls.push((fi as u32, t, a));
                    }
                }
                Op::Call(v, _, a) => {
                    for t in closures(&vals[*v as usize]) {
                        calls.push((fi as u32, t, a));
                    }
                }
                Op::CallMethod(o, k, a, _) => {
                    let mut to = Vec::new();
                    for &s in &vals[*o as usize].objs {
                        let ns = [g.key_ix.get(k.as_str()).and_then(|&ki| g.nid.get(&NK::Field(s, ki))), g.nid.get(&NK::Dyn(s))];
                        for n in ns.into_iter().flatten() {
                            to.extend(closures(&g.nodes[*n as usize]));
                        }
                    }
                    if to.is_empty() {
                        // a receiver the solve does not know, or a method of its prototype: the only function of that name (a prediction)
                        if let Some(v) = named.get(k.as_str()).filter(|v| v.len() == 1) {
                            to.push(v[0]);
                        }
                    }
                    to.sort();
                    to.dedup();
                    for t in to {
                        calls.push((fi as u32, t, a));
                    }
                }
                _ => {}
            }
        }
    }
    // optimistic start: a parameter some call gives a value is int; then drop what a call contradicts, until stable
    let mut st: Vec<Vec<bool>> = g.funcs.iter().map(|f| vec![false; f.nparams as usize]).collect();
    for &(_, t, a) in &calls {
        for (i, _) in a.iter().enumerate().take(g.funcs[t as usize].nparams as usize) {
            st[t as usize][i] = true;
        }
    }
    let mut phis: Vec<Option<FxHashMap<ValId, Vec<Option<ValId>>>>> = vec![None; nf];
    loop {
        let mut changed = false;
        for &(c, t, a) in &calls {
            let np = g.funcs[t as usize].nparams as usize;
            for i in 0..np {
                if !st[t as usize][i] {
                    continue;
                }
                // a missing argument is undefined
                let ok = a.get(i).is_some_and(|&v| {
                    let ph = phis[c as usize].get_or_insert_with(|| phi_inputs(&g.funcs[c as usize]));
                    let mut seen = FxHashSet::default();
                    is_int(g, c, v, ph, &st, &mut seen, 0)
                });
                if !ok {
                    st[t as usize][i] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    st
}

/// block parameter → its inputs (None: an input the jumps do not show, e.g. an exception edge)
fn phi_inputs(f: &mir::Func) -> FxHashMap<ValId, Vec<Option<ValId>>> {
    let mut m: FxHashMap<ValId, Vec<Option<ValId>>> = FxHashMap::default();
    let mut add = |t: mir::BlockId, args: &[ValId]| {
        for (j, &p) in f.blocks[t as usize].params.iter().enumerate() {
            m.entry(p).or_default().push(args.get(j).copied());
        }
    };
    for b in &f.blocks {
        match &b.term {
            Term::Jump(t, a) => add(*t, a),
            Term::Branch(_, t, ta, e, ea) => {
                add(*t, ta);
                add(*e, ea);
            }
            _ => {}
        }
        for i in &b.insts {
            if let mir::Exc::To(t, a) = &i.exc {
                add(*t, a);
            }
        }
    }
    // resume / handler blocks entered other ways: their parameters have no listed inputs or fewer than arrive
    for (bi, b) in f.blocks.iter().enumerate() {
        if bi == 0 {
            for &p in &b.params {
                m.entry(p).or_default().push(None);
            }
        }
    }
    m
}

#[allow(clippy::too_many_arguments)]
fn is_int(g: &G, fi: u32, v: ValId, phis: &FxHashMap<ValId, Vec<Option<ValId>>>, st: &[Vec<bool>], seen: &mut FxHashSet<ValId>, depth: u32) -> bool {
    let av = &g.vals[fi as usize][v as usize];
    if av.only_num() && av.num.is_i32() {
        return true;
    }
    if depth > 12 {
        return false;
    }
    let Some(i) = g.def_inst(fi, v) else {
        // a block parameter: every input (a cycle counts as int: the other inputs decide)
        if !seen.insert(v) {
            return true;
        }
        return match phis.get(&v) {
            Some(ins) => !ins.is_empty() && ins.iter().all(|x| x.is_some_and(|x| is_int(g, fi, x, phis, st, seen, depth + 1))),
            None => false,
        };
    };
    let rec = |x: ValId, seen: &mut FxHashSet<ValId>| is_int(g, fi, x, phis, st, seen, depth + 1);
    match &i.op {
        Op::Const(Const::Num(c)) => c.fract() == 0.0 && *c >= -2147483648.0 && *c <= 2147483647.0 && !(*c == 0.0 && c.is_sign_negative()),
        Op::Bin(BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr, ..) => true,
        Op::Unary(UnOp::BitNot, _) => true,
        Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Mod, a, b) => {
            let (a, b) = (*a, *b);
            rec(a, seen) && rec(b, seen)
        }
        Op::CallMethod(_, k, ..) => k == "charCodeAt" || k == "codePointAt",
        Op::GetProp(_, k) => k == "length",
        Op::Param(n) => st[fi as usize].get(*n as usize).copied().unwrap_or(false),
        Op::TypeChk(x, _) | Op::ToNum(x) => {
            let x = *x;
            rec(x, seen)
        }
        _ => false,
    }
}

/// `s.charCodeAt(i)` (IPred::StrCharCode) whose every use is an operand of a bitwise operator: ToInt32 of the code unit
/// (or of NaN, out of range: 0) is all that is ever read, so the value is an int32 from the start (IPred::StrCharCodeI32,
/// Rep::I32): no double, no conversion at each use (entities' `(c0 << 25) | (c1 << 18) | …`).
/// The same for a typed array's element `t[k]` (IPred::Ta, k an integer: lir_opt.rs TaGet's condition): IPred::TaI32, the
/// element's ToInt32 read without a double (entities' `(bitset[c >>> 5] >>> c) & 1` on a Uint32Array; `mathint=off`: not).
pub(super) fn int_charcodes(f: &mir::Func, reps: &mut [Rep], insts: &mut BTreeMap<ValId, IPred>) {
    let ta_int = |v: ValId| {
        mathint()
            && f.blocks.iter().flat_map(|b| b.insts.iter()).find(|i| i.dst == v).is_some_and(|i| matches!(&i.op, Op::GetElem(_, k) if matches!(reps[*k as usize], Rep::I32 | Rep::I64)))
    };
    let mut ok: FxHashMap<ValId, bool> = insts.iter().filter(|(v, p)| **p == IPred::StrCharCode || (matches!(p, IPred::Ta(_)) && ta_int(**v))).map(|(v, _)| (*v, true)).collect();
    if ok.is_empty() {
        return;
    }
    let no = |x: ValId, ok: &mut FxHashMap<ValId, bool>| {
        if let Some(e) = ok.get_mut(&x) {
            *e = false;
        }
    };
    for b in &f.blocks {
        for i in &b.insts {
            let bit = matches!(i.op, Op::Bin(BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr, ..) | Op::Unary(UnOp::BitNot, _));
            if !bit {
                for x in operands(&i.op) {
                    no(x, &mut ok);
                }
            }
            if let mir::Exc::To(_, a) = &i.exc {
                for &x in a {
                    no(x, &mut ok);
                }
            }
        }
        match &b.term {
            Term::Jump(_, a) => a.iter().for_each(|&x| no(x, &mut ok)),
            Term::Branch(c, _, ta, _, ea) => {
                no(*c, &mut ok);
                ta.iter().chain(ea.iter()).for_each(|&x| no(x, &mut ok));
            }
            Term::Return(x) | Term::Throw(x, ..) => no(*x, &mut ok),
            Term::Yield { val, .. } | Term::Await { val, .. } => no(*val, &mut ok),
            Term::Unreachable => {}
        }
    }
    for (v, good) in ok {
        if good {
            reps[v as usize] = Rep::I32;
            let p = match insts.get(&v) {
                Some(IPred::Ta(ek)) => IPred::TaI32(*ek),
                _ => IPred::StrCharCodeI32,
            };
            insts.insert(v, p);
        }
    }
}

/// TSN_V2_OPT=wadd=off (or TSN_V2_WADD=off): no `wrap_adds`
fn wadd() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| mathint() && setting("TSN_V2_WADD", "wadd").is_none_or(|v| v != "off"))
}

/// `a + b` / `a - b` whose every use is an operand of a bitwise operator, so only ToInt32 of the sum is ever read, with
/// int32 operands: proven ones (Rep::I32) and integer elements of a typed array (IPred::Ta of kind Int8 .. Uint32 by an
/// integer key) whose uses are such sums or bitwise operands. The sum of two such is exact (|a ± b| < 2^33), so its ToInt32
/// is the low 32 bits of the integer sum: IPred::WAdd (I32), no double and no conversion (bcryptjs's `_encipher`:
/// `n = S[l >>> 24]; n += S[0x100 | ((l >> 16) & 0xff)]; n ^= ...` on Int32Arrays). An element past the end is undefined,
/// the sum NaN, its ToInt32 0: the element is read as IPred::TaW (I64, TSN2P_W past the end) and the sum tests for it.
/// One level: an operand that is itself such a sum is a double sum's ToInt32 no longer (not taken).
pub(super) fn wrap_adds(f: &mir::Func, reps: &mut [Rep], insts: &mut BTreeMap<ValId, IPred>) {
    if !wadd() {
        return;
    }
    // every use of each value: a bitwise operand (None) or an operand of the add `Some(dst)`; anything else: `other`
    let mut uses: FxHashMap<ValId, Vec<Option<ValId>>> = FxHashMap::default();
    let mut other: FxHashSet<ValId> = FxHashSet::default();
    let mut def: FxHashMap<ValId, &mir::Inst> = FxHashMap::default();
    for b in &f.blocks {
        for i in &b.insts {
            def.insert(i.dst, i);
            match &i.op {
                Op::Bin(BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr, x, y) => {
                    uses.entry(*x).or_default().push(None);
                    uses.entry(*y).or_default().push(None);
                }
                Op::Unary(UnOp::BitNot, x) => uses.entry(*x).or_default().push(None),
                Op::Bin(BinOp::Add | BinOp::Sub, x, y) => {
                    uses.entry(*x).or_default().push(Some(i.dst));
                    uses.entry(*y).or_default().push(Some(i.dst));
                }
                op => other.extend(operands(op)),
            }
            if let mir::Exc::To(_, a) = &i.exc {
                other.extend(a.iter().copied());
            }
        }
        match &b.term {
            Term::Jump(_, a) => other.extend(a.iter().copied()),
            Term::Branch(c, _, ta, _, ea) => {
                other.insert(*c);
                other.extend(ta.iter().chain(ea.iter()).copied());
            }
            Term::Return(x) | Term::Throw(x, ..) => {
                other.insert(*x);
            }
            Term::Yield { val, .. } | Term::Await { val, .. } => {
                other.insert(*val);
            }
            Term::Unreachable => {}
        }
    }
    let bit_only = |v: ValId| !other.contains(&v) && uses.get(&v).is_some_and(|u| u.iter().all(|x| x.is_none()));
    // an integer typed-array element read by an integer key (the condition of lir_opt.rs TaGet)
    let ta_int = |v: ValId| match (insts.get(&v), def.get(&v).map(|i| &i.op)) {
        (Some(IPred::Ta(ek) | IPred::TaI32(ek)), Some(Op::GetElem(_, k))) if *ek <= 6 && matches!(reps[*k as usize], Rep::I32 | Rep::I64) => Some(*ek),
        _ => None,
    };
    let mut adds: FxHashSet<ValId> = def
        .values()
        .filter(|i| matches!(i.op, Op::Bin(BinOp::Add | BinOp::Sub, ..)) && bit_only(i.dst) && matches!(insts.get(&i.dst), None | Some(IPred::NumPrim)))
        .map(|i| i.dst)
        .collect();
    loop {
        let ok_operand = |x: ValId, adds: &FxHashSet<ValId>| {
            reps[x as usize] == Rep::I32 && !adds.contains(&x)
                || ta_int(x).is_some() && !other.contains(&x) && uses.get(&x).is_some_and(|u| u.iter().all(|d| d.is_none_or(|d| adds.contains(&d))))
        };
        let drop: Vec<ValId> = adds
            .iter()
            .copied()
            .filter(|a| {
                let Op::Bin(_, x, y) = def[a].op else { unreachable!() };
                !ok_operand(x, &adds) || !ok_operand(y, &adds)
            })
            .collect();
        if drop.is_empty() {
            break;
        }
        for d in drop {
            adds.remove(&d);
        }
    }
    let mut elems: Vec<(ValId, u32)> = Vec::new();
    for &a in &adds {
        let Op::Bin(_, x, y) = def[&a].op else { unreachable!() };
        for v in [x, y] {
            if let Some(ek) = ta_int(v)
                && reps[v as usize] != Rep::I32
            {
                elems.push((v, ek));
            }
        }
    }
    for (v, ek) in elems {
        insts.insert(v, IPred::TaW(ek));
        reps[v as usize] = Rep::I64;
    }
    for a in adds {
        insts.insert(a, IPred::WAdd);
        reps[a as usize] = Rep::I32;
    }
}

/// The code unit of a one-unit string constant.
pub(crate) fn unit_const(f: &mir::Func, x: ValId) -> Option<u16> {
    f.blocks.iter().flat_map(|b| b.insts.iter()).find(|i| i.dst == x).and_then(|i| match &i.op {
        Op::Const(mir::Const::Str(s)) => {
            let mut u = crate::js_string::units(s);
            match (u.next(), u.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            }
        }
        _ => None,
    })
}

/// `s[i]` (IPred::StrElem) whose every use is `=== "c"` / `!== "c"` with a one-unit string constant, or the argument of
/// `"<short constant>".includes(…)` (that call: IPred::StrElemIn): the one-unit string
/// is never made; each comparison reads the code unit (IPred::StrElemEq; lir_opt.rs `bin`: partial-json's
/// `jsonString[index] !== '"'`).
pub(super) fn str_elem_eqs(f: &mir::Func, insts: &mut BTreeMap<ValId, IPred>) {
    let mut ok: FxHashMap<ValId, bool> = insts.iter().filter(|(_, p)| **p == IPred::StrElem).map(|(v, _)| (*v, true)).collect();
    if ok.is_empty() {
        return;
    }
    let units: FxHashSet<ValId> = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .filter(|i| matches!(&i.op, Op::Const(mir::Const::Str(s)) if crate::js_string::units(s).take(2).count() == 1))
        .map(|i| i.dst)
        .collect();
    let lits: FxHashSet<ValId> = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .filter(|i| matches!(&i.op, Op::Const(mir::Const::Str(s)) if s.len() <= 16))
        .map(|i| i.dst)
        .collect();
    let mut ins = Vec::new();
    let no = |x: ValId, ok: &mut FxHashMap<ValId, bool>| {
        if let Some(e) = ok.get_mut(&x) {
            *e = false;
        }
    };
    for b in &f.blocks {
        for i in &b.insts {
            match &i.op {
                Op::Bin(BinOp::StrictEq | BinOp::StrictNe, a, c) if (ok.contains_key(a) && units.contains(c)) || (ok.contains_key(c) && units.contains(a)) => {}
                // `" \n\r\t".includes(s[i])`: a short constant searched for the unit
                Op::CallMethod(r, n, args, m)
                    if n == "includes"
                        && args.len() == 1
                        && ok.contains_key(&args[0])
                        && lits.contains(r)
                        && *r != args[0]
                        && *m != Some(args[0])
                        && insts.get(&i.dst) == Some(&IPred::StrNative("tsn2_strp_includes")) =>
                {
                    ins.push((i.dst, args[0]))
                }
                op => {
                    for x in operands(op) {
                        no(x, &mut ok);
                    }
                }
            }
            if let mir::Exc::To(_, a) = &i.exc {
                for &x in a {
                    no(x, &mut ok);
                }
            }
        }
        match &b.term {
            Term::Jump(_, a) => a.iter().for_each(|&x| no(x, &mut ok)),
            Term::Branch(c, _, ta, _, ea) => {
                no(*c, &mut ok);
                ta.iter().chain(ea.iter()).for_each(|&x| no(x, &mut ok));
            }
            Term::Return(x) | Term::Throw(x, ..) => no(*x, &mut ok),
            Term::Yield { val, .. } | Term::Await { val, .. } => no(*val, &mut ok),
            Term::Unreachable => {}
        }
    }
    for (c, x) in ins {
        if ok[&x] {
            insts.insert(c, IPred::StrElemIn);
        }
    }
    for (v, good) in ok {
        if good {
            insts.insert(v, IPred::StrElemEq);
        }
    }
}
