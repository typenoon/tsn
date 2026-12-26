//! Heat: the one source of "how often does this run" for the compiler's size / speed trade-offs (docs/ago-v2.md "Heat").
//! A function, block or call is cold, warm or hot. Source: the AGO hints first (src/hints.rs: an agent's or
//! tools/ago-profile.sh's facts about a typical run), else the static estimate (predict_hot.rs: a loop may run it / a loop
//! calls it directly; a block's loop depth). Consumers: gcc's hot / cold attributes and branch expectations (emit_c.rs),
//! the out-of-line fast paths (emit_c_cold.rs: `func`, through driver.rs `heat` and per block), the inline budgets and the
//! contracts (inline.rs, predict_contract.rs: `func`, `adjust`).
//!
//! The hint table is per build (one program per process): `install` is called once the hints are resolved (driver.rs).
//! Nothing but speed and size depends on it. Each consumer has its own switch in `TSN_V2_AGO` (`on()`).
use super::hints::{InnerKind, Resolved};
use super::hir::DeclId;
use rustc_hash::FxHashMap;
use std::sync::RwLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Heat {
    /// not run in a typical run (or about once): optimize for size, out of the way
    Cold,
    Warm,
    /// where the time goes
    Hot,
}

/// entries per run from which `@calls` alone means hot
pub const HOT_CALLS: f64 = 1e4;

impl Heat {
    pub fn of_calls(n: f64) -> Heat {
        if n < 1.0 {
            Heat::Cold
        } else if n >= HOT_CALLS {
            Heat::Hot
        } else {
            Heat::Warm
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Hint,
    Static,
}

/// The consumers, each switchable: `TSN_V2_AGO=<list>` (default `attr,expect,heat,spec`; `-x` drops one, `off` / `none` all).
/// `attr`: gcc hot / cold function attributes; `expect`: `__builtin_expect` on hinted branches and loop exits; `heat`: the
/// compiler's own decisions (out-of-line fast paths, inline budgets); `spec`: specialized clones behind entry checks (parameter
/// kinds, shapes, targets).
pub fn on(what: &str) -> bool {
    static S: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let s = S.get_or_init(|| {
        let v = std::env::var("TSN_V2_AGO").unwrap_or_default();
        let toks: Vec<&str> = v.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
        if toks.iter().any(|t| matches!(*t, "off" | "none" | "0")) {
            return Vec::new();
        }
        let plain: Vec<String> = toks.iter().filter(|t| !t.starts_with('-') && !matches!(**t, "all" | "on")).map(|t| t.to_string()).collect();
        let mut set = if plain.is_empty() { ["attr", "expect", "heat", "spec"].iter().map(|s| s.to_string()).collect() } else { plain };
        set.retain(|x| !toks.contains(&format!("-{x}").as_str()));
        set
    });
    s.iter().any(|x| x == what)
}

#[derive(Default)]
struct Table {
    fns: FxHashMap<DeclId, Heat>,
    calls: FxHashMap<DeclId, f64>,
    /// per function: (source line of the point, column, fact) with absolute lines
    inner: FxHashMap<DeclId, Vec<(u32, u32, InnerKind)>>,
    /// per function: the source offsets of each point's line [lo, hi) (or its column: [lo+col-1, hi)), fact
    spans: FxHashMap<DeclId, Vec<(u32, u32, InnerKind)>>,
    /// the driver's static estimate of every function (record_static), for consumers without it (c_attr's `o3`)
    stat: FxHashMap<DeclId, Heat>,
}

fn table() -> &'static RwLock<Table> {
    static T: std::sync::OnceLock<RwLock<Table>> = std::sync::OnceLock::new();
    T.get_or_init(Default::default)
}

/// Install the resolved hints of this build. `first_line`: a function's declaration line (inner points are relative to it).
/// `line_span(d, line)`: the source offsets [lo, hi) of a line of `d`'s module.
pub fn install(r: &Resolved, first_line: &dyn Fn(DeclId) -> Option<u32>, line_span: &dyn Fn(DeclId, u32) -> Option<(u32, u32)>) {
    let mut t = table().write().unwrap();
    t.fns = r.heat.iter().map(|(&d, &h)| (d, h)).collect();
    t.calls = r.calls.iter().map(|(&d, &c)| (d, c)).collect();
    t.inner = r.inner.iter().filter_map(|(&d, v)| first_line(d).map(|l0| (d, v.iter().map(|i| (l0 + i.line, i.col, i.what.clone())).collect()))).collect();
    let mut spans: FxHashMap<DeclId, Vec<(u32, u32, InnerKind)>> = FxHashMap::default();
    for (d, v) in &t.inner {
        for (line, col, k) in v {
            if let Some((lo, hi)) = line_span(*d, *line) {
                let lo = if *col > 0 { (lo + col - 1).min(hi) } else { lo };
                spans.entry(*d).or_default().push((lo, hi, k.clone()));
            }
        }
    }
    t.spans = spans;
}

/// What of the hints a function's unit text depends on (driver.rs unit cache key).
pub fn unit_facts(d: DeclId) -> String {
    if !on("expect") {
        return String::new();
    }
    // An unhinted function can now get an automatic branch expectation.
    let t = table().read().unwrap();
    if !t.inner.contains_key(&d) {
        return "auto".into();
    }
    t.spans.get(&d).map(|v| format!("{v:?}")).unwrap_or_default()
}

/// The hinted branch direction of function `d` at source offset `off` (`@likely` / `@unlikely` whose line holds it).
pub fn likely_at(d: DeclId, off: u32) -> Option<bool> {
    if !on("expect") {
        return None;
    }
    let t = table().read().unwrap();
    t.spans.get(&d)?.iter().find_map(|(lo, hi, k)| match k {
        InnerKind::Likely(b) if off >= *lo && off < *hi => Some(*b),
        _ => None,
    })
}

/// A clone of `orig` (AGO parameter clones, callback specializations): the same heat.
pub fn alias(clone: DeclId, orig: DeclId) {
    let mut t = table().write().unwrap();
    if let Some(&h) = t.fns.get(&orig) {
        t.fns.insert(clone, h);
    }
    if let Some(v) = t.inner.get(&orig).cloned() {
        t.inner.insert(clone, v);
    }
    if let Some(v) = t.spans.get(&orig).cloned() {
        t.spans.insert(clone, v);
    }
}

/// The hinted heat of function `d`, if any.
pub fn hinted(d: DeclId) -> Option<Heat> {
    table().read().unwrap().fns.get(&d).copied()
}

/// How many functions have a hinted heat (statistics).
pub fn hinted_count() -> (usize, usize, usize) {
    let t = table().read().unwrap();
    let c = |h: Heat| t.fns.values().filter(|&&x| x == h).count();
    (c(Heat::Hot), c(Heat::Warm), c(Heat::Cold))
}

/// The static estimate of a function (predict_hot.rs): no loop runs it → cold; a loop calls it directly → hot; else warm.
pub fn static_func(repeated: bool, loop_callee: bool) -> Heat {
    if !repeated {
        Heat::Cold
    } else if loop_callee {
        Heat::Hot
    } else {
        Heat::Warm
    }
}

/// The heat of function `d`: its hint (when `heat` is on), else `stat` (the static estimate, `static_func`).
pub fn func(d: DeclId, stat: Heat) -> (Heat, Source) {
    match hinted(d).filter(|_| on("heat")) {
        Some(h) => (h, Source::Hint),
        None => (stat, Source::Static),
    }
}

/// The heat of a call or block of function `f` at loop depth `depth` (static: depth ≥ 1 in a warm or hot function is hot,
/// depth 0 has the function's heat); a cold function's blocks are cold whatever their depth (hinted: the run does not reach it).
pub fn block(f: DeclId, fheat: Heat, depth: u32) -> Heat {
    match (hinted(f).filter(|_| on("heat")), fheat) {
        (Some(Heat::Cold), _) => Heat::Cold,
        (_, Heat::Cold) if depth == 0 => Heat::Cold,
        _ if depth >= 1 => Heat::Hot,
        (_, h) => h,
    }
}

/// The hinted facts inside function `d` at source line `line` (absolute, 1-based): (column, fact).
pub fn inner_at(d: DeclId, line: u32) -> Vec<(u32, InnerKind)> {
    table().read().unwrap().inner.get(&d).map(|v| v.iter().filter(|x| x.0 == line).map(|x| (x.1, x.2.clone())).collect()).unwrap_or_default()
}

/// Has function `d` hinted inner facts?
pub fn has_inner(d: DeclId) -> bool {
    table().read().unwrap().inner.contains_key(&d)
}

/// A static heat level (0 = no loop runs it, 1 = a loop may, 2 and more = in a loop / called by one: predict_hot.rs, the
/// contract inline budgets) adjusted by the hints: hinted cold → 0, hinted hot → at least 2, warm or no hint → unchanged.
pub fn adjust(f: DeclId, level: u32) -> u32 {
    match hinted(f).filter(|_| on("heat")) {
        Some(Heat::Cold) => 0,
        Some(Heat::Hot) => level.max(2),
        _ => level,
    }
}

/// The largest callee MIR inlining copies into `caller` (inline.rs), from its static limit: a hinted hot caller twice the
/// limit; a hinted cold caller or callee only the smallest callees (12: accessors, small helpers).
pub fn inline_limit(caller: DeclId, callee: DeclId, limit: usize) -> usize {
    if !on("heat") {
        return limit;
    }
    match (hinted(caller), hinted(callee)) {
        (Some(Heat::Cold), _) | (_, Some(Heat::Cold)) => limit.min(12),
        (Some(Heat::Hot), _) => limit * 2,
        _ => limit,
    }
}

/// Record the static estimate of function `d` (driver.rs, with the per-function heat).
pub fn record_static(d: DeclId, h: Heat) {
    table().write().unwrap().stat.insert(d, h);
}

/// The alignment of hot functions' entries (`falign=<n>` in TSN_V2_OPT, or TSN_V2_FALIGN; 0: gcc's own, 16). A program of
/// a few hundred milliseconds moves by 5 – 7 % with where its hot functions land in the cache lines (docs/REPORT-v2int.md
/// "alignment"); a hot function on a line of its own does not depend on what was emitted before it. Cold and warm
/// functions keep gcc's alignment: the padding is paid only where it can matter.
pub fn hot_align() -> u32 {
    static A: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *A.get_or_init(|| {
        let v = std::env::var("TSN_V2_FALIGN").ok().or_else(|| {
            let opt = std::env::var("TSN_V2_OPT").unwrap_or_default();
            opt.split(',').map(str::trim).find_map(|t| t.strip_prefix("falign=").map(str::to_string))
        });
        v.and_then(|x| x.parse::<u32>().ok()).filter(|n| *n == 0 || (n.is_power_of_two() && (16..=4096).contains(n))).unwrap_or(HOT_ALIGN)
    })
}
/// `hot_align`'s default.
pub const HOT_ALIGN: u32 = 0;

/// gcc's function attribute for function `d` (emit_c.rs prototypes): `hot` / `cold` from its hint (`attr` on); with `o3`
/// (opt-in: TSN_V2_AGO=…,o3) every hot function — hinted, else the static estimate — `optimize("O3")` too; a hot function
/// (hinted, else the static estimate) is aligned to `hot_align`.
pub fn c_attr(d: DeclId) -> &'static str {
    let hint = hinted(d).filter(|_| on("attr"));
    let hot = match hinted(d) { Some(h) => h == Heat::Hot, None => table().read().unwrap().stat.get(&d) == Some(&Heat::Hot) };
    let o3 = !cfg!(target_os = "macos") && on("o3") && hot;
    let base = match (hint, o3) {
        (Some(Heat::Hot), true) => "__attribute__((hot, optimize(\"O3\"))) ",
        (_, true) => "__attribute__((optimize(\"O3\"))) ",
        (Some(Heat::Hot), false) => "__attribute__((hot)) ",
        (Some(Heat::Cold), _) => "__attribute__((cold)) ",
        _ => "",
    };
    let a = hot_align();
    if a == 0 || !hot || base.contains("cold") {
        return base;
    }
    // (a handful of combinations: interned)
    static T: std::sync::OnceLock<std::sync::Mutex<FxHashMap<&'static str, &'static str>>> = std::sync::OnceLock::new();
    let mut t = T.get_or_init(Default::default).lock().unwrap();
    t.entry(base).or_insert_with(|| Box::leak(format!("{base}__attribute__((aligned({a}))) ").into_boxed_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calls() {
        assert_eq!(Heat::of_calls(0.0), Heat::Cold);
        assert_eq!(Heat::of_calls(10.0), Heat::Warm);
        assert_eq!(Heat::of_calls(1e6), Heat::Hot);
        assert!(Heat::Cold < Heat::Hot);
    }
}

/// An array method's inline loop (IPred::ArrIter: forEach / map / filter / reduce of a proven array, the callback's direct
/// entry called in a copy of the native's loop, lir_opt.rs `arr_iter`) only where a loop may run it: a call in a cold block
/// (`block`: depth 0 of a function no loop runs, or a hinted cold function; not a warm one: p-queue 1-2% slower) calls the
/// lib method through the prototype-chain IC (IPred::ProtoIC, as before the array was proven; no IC: the generic call). highlight.js's language
/// definitions (run once, dozens of `.map(cb)` each) were +33 KB of .text with the copies (docs/REPORT-v2gc2.md).
/// `TSN_V2_ARRITER_COLD=0` / `arriter_cold=0` in TSN_V2_OPT: every proven site keeps its copy.
pub fn cold_arr_iter(preds: &mut crate::predict::Predictions, funcs: &[crate::mir::Func], repeated: Option<&rustc_hash::FxHashSet<DeclId>>, loop_callees: Option<&rustc_hash::FxHashSet<DeclId>>, pic: bool) {
    use crate::predict::IPred;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let opt = std::env::var("TSN_V2_OPT").unwrap_or_default();
        let v = std::env::var("TSN_V2_ARRITER_COLD").ok().or_else(|| opt.split(',').find_map(|t| t.trim().strip_prefix("arriter_cold=").map(str::to_string)));
        v.as_deref() != Some("0")
    });
    if !on {
        return;
    }
    for f in funcs {
        let Some(fp) = preds.funcs.get_mut(&f.id) else { continue };
        if !fp.insts.values().any(|p| matches!(p, IPred::ArrIter(_))) {
            continue;
        }
        let h = func(f.id, static_func(repeated.is_none_or(|r| r.contains(&f.id)), loop_callees.is_some_and(|r| r.contains(&f.id)))).0;
        let depth = crate::predict::loop_depth(f);
        for (bi, b) in f.blocks.iter().enumerate() {
            if block(f.id, h, depth[bi]) != Heat::Cold {
                continue;
            }
            for i in &b.insts {
                if matches!(fp.insts.get(&i.dst), Some(IPred::ArrIter(_))) {
                    if pic {
                        fp.insts.insert(i.dst, IPred::ProtoIC);
                    } else {
                        fp.insts.remove(&i.dst);
                    }
                }
            }
        }
    }
}
