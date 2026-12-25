//! The v2 build driver (docs/design-v2-ir.md §0.1). Stages and what may run in parallel:
//!   1. module order + module-level declarations (serial, cheap)
//!   2. HIR per module (serial: the only stage that touches the checker)
//!   3. MIR per module, then LIR + C per function: pure functions of their input → parallel, and cached on disk by the
//!      content hash of the input (a function whose MIR did not change is not re-specialized or re-emitted)
//!   4. link: sorts units by content-addressed names, so the output does not depend on scheduling.
use super::emit_c::{self, Unit};
use super::lir::LTy;
use super::predict::{self, FuncPred, Shape};
use super::{hints, hir, lir, mir};
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::OnceLock;

/// What changes every cached product when the compiler changes: the hash of this executable.
fn compiler_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let mut h = crate::driver::Fnv::new();
        if let Ok(b) = std::env::current_exe().and_then(std::fs::read) {
            h.field(&b);
        }
        h.hex()
    })
}

/// The on-disk cache directory: $TSN_V2_CACHE (no cache when unset or empty).
fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("TSN_V2_CACHE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Content key of one function's emission: the compiler, the function's complete MIR, and the predictions its
/// specialization reads (docs/design-v2-ir.md §0: LIR = MIR hash + fingerprint of the prediction entries it read).
/// Also the summary facts it read (which of its direct callees cannot throw).
fn unit_key(f: &mir::Func, p: &FuncPred, nothrow: &Nothrow, heat: u8) -> String {
    let mut h = crate::driver::Fnv::new();
    h.field(compiler_id().as_bytes()).field(b"unit/10").field(&[heat, super::lir_opt::init_run_on() as u8, super::lir_opt::lit_pick_on() as u8, super::lir_sink::level(), super::lir_cat::prefix_on() as u8]).field(format!("{f:?}").as_bytes()).field(p.fingerprint().as_bytes());
    // the switches of docs/REPORT-v2num.md (Math inline by heat, the dual o[i] / o.length forms)
    h.field(&[super::predict::pspec::mathinl(), super::predict::pspec::dual(), super::predict::pspec::dualk()]).field(&super::predict::pspec::mathinl_small().to_le_bytes());
    h.field(format!("{:?}", read_facts(f, nothrow)).as_bytes());
    // the AGO facts the unit's text depends on (src/heat.rs: branch expectations)
    h.field(super::heat::unit_facts(f.id).as_bytes());
    // the regular expressions its module variables are predicted to hold (src/re_pred.rs)
    h.field(super::re_pred::unit_facts(f).as_bytes());
    // A compiled literal also affects method lookup ordering (lir_mload).
    h.field(&[std::env::var_os("TSN_V2_NO_REGEX_C").is_some() as u8]);
    h.field(format!("{:?}", super::regex_c::wide_mode()).as_bytes());
    h.hex()
}

fn lty_code(t: LTy) -> u8 {
    match t {
        LTy::V => 0,
        LTy::F64 => 1,
        LTy::Bool => 2,
        LTy::Cell => 3,
        LTy::I32 => 4,
        LTy::I64 => 5,
    }
}
fn lty_of(c: u8) -> Option<LTy> {
    Some(match c {
        0 => LTy::V,
        1 => LTy::F64,
        2 => LTy::Bool,
        3 => LTy::Cell,
        4 => LTy::I32,
        5 => LTy::I64,
        _ => return None,
    })
}

#[path = "lir_getter.rs"]
mod getter;
#[path = "lir_borrow.rs"]
mod borrow;
#[path = "lir_set.rs"]
mod local_set;
type Nothrow = rustc_hash::FxHashSet<hir::DeclId>;

/// The direct callees of `f` the throws summary proved not to throw (sorted).
fn read_facts(f: &mir::Func, nothrow: &Nothrow) -> Vec<hir::DeclId> {
    let mut v: Vec<hir::DeclId> = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .filter_map(|i| match &i.op {
            mir::Op::CallDirect(d, _) if nothrow.contains(d) => Some(*d),
            _ => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

fn put_str(o: &mut Vec<u8>, s: &str) {
    o.extend_from_slice(&(s.len() as u64).to_le_bytes());
    o.extend_from_slice(s.as_bytes());
}
fn get_str(b: &[u8], at: &mut usize) -> Option<String> {
    let n = u64::from_le_bytes(b.get(*at..*at + 8)?.try_into().ok()?) as usize;
    *at += 8;
    let s = std::str::from_utf8(b.get(*at..*at + n)?).ok()?.to_string();
    *at += n;
    Some(s)
}
fn encode(u: &Unit) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend_from_slice(&u.id.0.to_le_bytes());
    o.extend_from_slice(&u.nparams.to_le_bytes());
    o.extend_from_slice(&u.inst_hint.to_le_bytes());
    o.extend_from_slice(&u.length.to_le_bytes());
    o.push(u.construct as u8 | (u.plain_ctor as u8) << 1);
    put_str(&mut o, &u.name);
    put_str(&mut o, &u.text);
    put_str(&mut o, &u.entry_text);
    o.extend_from_slice(&(u.ptys.len() as u64).to_le_bytes());
    o.extend(u.ptys.iter().map(|&t| lty_code(t)));
    o.push(lty_code(u.rty));
    o.extend_from_slice(&(u.mods.len() as u64).to_le_bytes());
    for (d, t) in &u.mods {
        o.extend_from_slice(&d.0.to_le_bytes());
        o.push(lty_code(*t));
    }
    o.extend_from_slice(&(u.shapes.len() as u64).to_le_bytes());
    for sh in &u.shapes {
        o.extend_from_slice(&sh.cap.to_le_bytes());
        o.extend_from_slice(&(sh.keys.len() as u64).to_le_bytes());
        for k in &sh.keys {
            put_str(&mut o, k);
        }
    }
    o.extend_from_slice(&(u.strings.len() as u64).to_le_bytes());
    for s in &u.strings {
        put_str(&mut o, s);
    }
    o.extend_from_slice(&(u.lines.len() as u64).to_le_bytes());
    for l in &u.lines {
        put_str(&mut o, &l.url);
        o.extend_from_slice(&l.line.to_le_bytes());
        put_str(&mut o, &l.text.text);
    }
    o.extend_from_slice(&(u.assumed.calls.len() as u64).to_le_bytes());
    for (d, a, r) in &u.assumed.calls {
        o.extend_from_slice(&d.0.to_le_bytes());
        o.extend_from_slice(&(a.len() as u64).to_le_bytes());
        o.extend(a.iter().map(|&t| lty_code(t)));
        o.push(lty_code(*r));
    }
    o.extend_from_slice(&(u.assumed.mods.len() as u64).to_le_bytes());
    for (d, t) in &u.assumed.mods {
        o.extend_from_slice(&d.0.to_le_bytes());
        o.push(lty_code(*t));
    }
    o.extend_from_slice(&(u.mod_seqs.len() as u64).to_le_bytes());
    for (h, steps) in &u.mod_seqs {
        o.extend_from_slice(&h.to_le_bytes());
        o.extend_from_slice(&(steps.len() as u64).to_le_bytes());
        for s in steps {
            o.extend_from_slice(&s.flag.0.to_le_bytes());
            o.extend_from_slice(&s.func.0.to_le_bytes());
            o.push(s.kind as u8);
        }
    }
    o.extend_from_slice(&(u.fnsyms.len() as u64).to_le_bytes());
    for s in &u.fnsyms {
        o.extend_from_slice(&s.id.to_le_bytes());
        put_str(&mut o, &s.name);
        put_str(&mut o, &s.url);
        o.extend_from_slice(&s.kind.to_le_bytes());
    }
    o
}
fn decode(b: &[u8]) -> Option<Unit> {
    let id = hir::DeclId(u64::from_le_bytes(b.get(0..8)?.try_into().ok()?));
    let nparams = u32::from_le_bytes(b.get(8..12)?.try_into().ok()?);
    let inst_hint = u32::from_le_bytes(b.get(12..16)?.try_into().ok()?);
    let length = u32::from_le_bytes(b.get(16..20)?.try_into().ok()?);
    let (construct, plain_ctor) = (*b.get(20)? & 1 != 0, *b.get(20)? & 2 != 0);
    let mut at = 21;
    let name = get_str(b, &mut at)?;
    let text = get_str(b, &mut at)?;
    let entry_text = get_str(b, &mut at)?;
    let get_u64 = |at: &mut usize| -> Option<u64> {
        let v = u64::from_le_bytes(b.get(*at..*at + 8)?.try_into().ok()?);
        *at += 8;
        Some(v)
    };
    let np = get_u64(&mut at)? as usize;
    let mut ptys = Vec::with_capacity(np);
    for _ in 0..np {
        ptys.push(lty_of(*b.get(at)?)?);
        at += 1;
    }
    let rty = lty_of(*b.get(at)?)?;
    at += 1;
    let nm = get_u64(&mut at)? as usize;
    let mut mods = Vec::with_capacity(nm);
    for _ in 0..nm {
        let d = hir::DeclId(get_u64(&mut at)?);
        mods.push((d, lty_of(*b.get(at)?)?));
        at += 1;
    }
    let nsh = get_u64(&mut at)? as usize;
    let mut shapes = Vec::with_capacity(nsh);
    for _ in 0..nsh {
        let cap = u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        let nk = get_u64(&mut at)? as usize;
        let mut keys = Vec::with_capacity(nk);
        for _ in 0..nk {
            keys.push(get_str(b, &mut at)?);
        }
        shapes.push(Shape { cap, keys });
    }
    let n = u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?) as usize;
    at += 8;
    let mut strings = Vec::with_capacity(n);
    for _ in 0..n {
        strings.push(get_str(b, &mut at)?);
    }
    let n = get_u64(&mut at)? as usize;
    let mut lines = Vec::with_capacity(n);
    for _ in 0..n {
        let url = get_str(b, &mut at)?;
        let line = u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        lines.push(super::emit_c::srcpos::SrcLine { url, line, text: hir::LineText::new(&get_str(b, &mut at)?) });
    }
    let mut assumed = super::lir_verify::Assumed::default();
    for _ in 0..get_u64(&mut at)? {
        let d = hir::DeclId(get_u64(&mut at)?);
        let na = get_u64(&mut at)? as usize;
        let mut a = Vec::with_capacity(na);
        for _ in 0..na {
            a.push(lty_of(*b.get(at)?)?);
            at += 1;
        }
        let r = lty_of(*b.get(at)?)?;
        at += 1;
        assumed.calls.push((d, a, r));
    }
    for _ in 0..get_u64(&mut at)? {
        let d = hir::DeclId(get_u64(&mut at)?);
        assumed.mods.push((d, lty_of(*b.get(at)?)?));
        at += 1;
    }
    let nms = get_u64(&mut at)? as usize;
    let mut mod_seqs = Vec::with_capacity(nms);
    for _ in 0..nms {
        let h = get_u64(&mut at)?;
        let ns = get_u64(&mut at)? as usize;
        let mut steps = Vec::with_capacity(ns);
        for _ in 0..ns {
            let flag = hir::DeclId(get_u64(&mut at)?);
            let func = hir::DeclId(get_u64(&mut at)?);
            let kind = match *b.get(at)? {
                0 => hir::ModEvalKind::Guarded,
                1 => hir::ModEvalKind::Cached,
                2 => hir::ModEvalKind::Once,
                _ => return None,
            };
            at += 1;
            steps.push(hir::ModStep { flag, func, kind });
        }
        mod_seqs.push((h, steps));
    }
    let nf = get_u64(&mut at)? as usize;
    let mut fnsyms = Vec::with_capacity(nf);
    for _ in 0..nf {
        let id = get_u64(&mut at)?;
        let name = get_str(b, &mut at)?;
        let url = get_str(b, &mut at)?;
        let kind = u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        fnsyms.push(super::emit_c::FnSym { id, name, url, kind });
    }
    (at == b.len()).then_some(Unit { id, name, nparams, construct, plain_ctor, inst_hint, length, ptys, rty, shapes, mods, strings, lines, text, entry_text, assumed, mod_seqs, fnsyms })
}

/// Lower one MIR function to optimized LIR (before C emission / verification).
/// `heat`: 0 no loop runs the function, 1 a loop may, 2 a loop calls it directly (predict_hot.rs)
fn lower_fn(f: &mir::Func, p: &FuncPred, nothrow: &Nothrow, heat: u8) -> (lir::LFunc, lir::Strings) {
    let mut strs = lir::Strings::default();
    let mut l = lir::LFunc { once: heat == 0, loop_callee: heat == 2, ..lir::specialize(f, &mut strs, p, nothrow) };
    // a hot function's patterns (its literals, what its sites are predicted to work on) also get their matchers for
    // two-byte subjects (regex_c.rs Wide)
    if heat == 2 {
        let wide: Vec<String> = strs.list.iter().filter(|s| super::regex_c::unmark(s).is_some()).filter_map(|s| super::regex_c::wide_mark(s)).collect();
        for w in wide {
            strs.intern(&w);
        }
    }
    super::lir_typeof::run(&mut l, &strs);
    super::lir_iter::run(&mut l, &strs);
    if p.iter_literals {
        super::lir_iter::local_arrays(&mut l);
    }
    super::lir_cat::run(&mut l, &strs);
    if super::lir_cat::prefix_on() {
        super::lir_cat::prefixes(&mut l);
    }
    super::lir_sink::run(&mut l);
    getter::run(&mut l, p);
    borrow::run(&mut l, &strs, p);
    if p.local_sets {
        local_set::run(&mut l);
    }
    // Math.floor / ceil / trunc / round outside loops (predict.rs made them calls of the runtime's functions): inline where
    // the function's heat says so (predict_pspec.rs mathinl)
    // (`small`: a function a loop may run whose body is short — colord's `round(number, digits)` helper, called from
    // everywhere but from no loop: the call would be most of its time)
    let small = || heat >= 1 && f.blocks.iter().map(|b| b.insts.len()).sum::<usize>() <= super::predict::pspec::mathinl_small();
    if match super::predict::pspec::mathinl() { 0 => false, 4 => heat == 2 || small(), 1 => heat == 2, 2 => heat >= 1, _ => true } {
        for i in l.blocks.iter_mut().flat_map(|b| b.insts.iter_mut()) {
            if let lir::LOp::Opt(super::lir_opt::OOp::MathFn(f, _)) = &mut i.op {
                if let Some(g) = super::predict::pspec::math_inline(f) {
                    *f = g;
                }
            }
        }
    }
    (l, strs)
}

/// heat: 0 no loop runs the function, 1 a loop may, 2 a loop calls it directly (predict_hot.rs)
fn compile_fn(f: &mir::Func, p: &FuncPred, nothrow: &Nothrow, heat: u8) -> Result<Unit, String> {
    let (mut l, strs) = lower_fn(f, p, nothrow, heat);
    let assumed = super::lir_verify::check(&l).map_err(|e| match f.locs.first() {
        Some(x) => format!("{e}\n  in {}:{}:{}", x.url, x.line, x.col),
        None => e,
    })?; // representation agreement (no silent conversion in the C)
    super::fncount::note(&l);
    super::acccount::ceiling(&mut l);
    let u = Unit { assumed, ..emit_c::emit_unit(&l, &strs) };
    #[cfg(feature = "forge")]
    if emit_c::forge::on() {
        emit_c::forge::try_function(&l, &strs);
    }
    Ok(u)
}

/// One function's unit, from the cache when its MIR and predictions were seen before. Returns (unit, cache hit).
fn unit(f: &mir::Func, p: &FuncPred, dir: Option<&PathBuf>, nothrow: &Nothrow, heat: u8) -> Result<(Unit, bool), String> {
    #[cfg(feature = "forge")]
    let dir = dir.filter(|_| !emit_c::forge::on());   // (--backend=forge lowers every function: no unit cache)
    let Some(dir) = dir.filter(|_| !super::fncount::on()) else { return Ok((compile_fn(f, p, nothrow, heat)?, false)) };
    let key = unit_key(f, p, nothrow, heat);
    let path = dir.join(&key[..2]).join(&key);
    if let Some(u) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
        return Ok((u, true));
    }
    let u = compile_fn(f, p, nothrow, heat)?;
    // write to a temporary name then rename: concurrent builds never see a partial entry
    if std::fs::create_dir_all(path.parent().unwrap()).is_ok() {
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, encode(&u)).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
    Ok((u, false))
}

/// The thread pool for work that recurses with the source's nesting (MIR building): threads with a 1 GB stack reservation
/// (only touched pages are committed).
fn deep_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| rayon::ThreadPoolBuilder::new().stack_size(1 << 30).thread_name(|i| format!("tsn-v2-{i}")).build().expect("v2: thread pool"))
}

/// One function lowered to LIR for `tsn audit`.
pub struct AuditFunc {
    pub lir: lir::LFunc,
    pub strs: lir::Strings,
    pub module: usize,
    /// `Some(orig_id)` when this function is a specialized `(hinted)` / receiver-contract clone.
    pub clone_of: Option<hir::DeclId>,
}

/// Whole-program LIR and specialization stats for `tsn audit` (no C emission or linking).
pub struct AuditLir {
    pub temps: rustc_hash::FxHashMap<hir::DeclId, Vec<super::mir_temps::Note>>,
    pub funcs: Vec<AuditFunc>,
    pub hinted_clones: usize,
    pub rcon_stats: predict::rcon::BudgetStats,
}

struct PreparedMir {
    funcs: Vec<mir::Func>,
    module_vars: Vec<hir::DeclId>,
    owner: rustc_hash::FxHashMap<hir::DeclId, usize>,
    preds: predict::Predictions,
    nothrow: Nothrow,
    repeated: Option<rustc_hash::FxHashSet<hir::DeclId>>,
    loop_callees: Option<rustc_hash::FxHashSet<hir::DeclId>>,
    inlined: Vec<String>,
    layout: super::emit_c::layout::Calls,
    resolved: hints::Resolved,
}

fn prepare_mir(mods: &[hir::Module], roots: &predict::Roots, opts: predict::Opts, hint_files: &hints::Hints,
    mut diagnostics: Option<&mut rustc_hash::FxHashMap<hir::DeclId, Vec<super::mir_temps::Note>>>) -> Result<PreparedMir, String> {
    let inits = &roots.inits;
    let mut resolved = hints::resolve(hint_files, mods);
    if !super::heat::on("spec") {
        resolved.by_func.clear();
    }
    // the hinted heat (src/heat.rs): inner points count lines from their function's declaration line
    let lines: rustc_hash::FxHashMap<hir::DeclId, u32> = mods.iter().flat_map(|m| m.decls.iter().map(|d| (d.id, d.line))).collect();
    let module_of: rustc_hash::FxHashMap<hir::DeclId, &str> = if resolved.inner.is_empty() { Default::default() } else { mods.iter().flat_map(|m| m.decls.iter().map(move |d| (d.id, m.path.as_str()))).collect() };
    let starts: rustc_hash::FxHashMap<&str, Vec<u32>> = module_of
        .values()
        .copied()
        .collect::<std::collections::BTreeSet<&str>>()
        .into_iter()
        .filter_map(|p| std::fs::read(p).ok().map(|b| (p, std::iter::once(0).chain(b.iter().enumerate().filter(|x| *x.1 == b'\n').map(|x| x.0 as u32 + 1)).collect())))
        .collect();
    super::heat::install(&resolved, &|d| lines.get(&d).copied(), &|d, line| {
        let s = starts.get(module_of.get(&d)?)?;
        let lo = *s.get(line.checked_sub(1)? as usize)?;
        Some((lo, s.get(line as usize).copied().unwrap_or(u32::MAX)))
    });
    // TSN_V2_DECLS=<file>: every function's declaration path (the AGO tools: tools/ago-profile.py, tools/ago-points.py):
    // `<fn id>\t<module>\t<path>\t<line>\t<parameters>`
    if let Some(p) = std::env::var_os("TSN_V2_DECLS").filter(|p| !p.is_empty()) {
        let mut t = String::new();
        for m in mods {
            for d in &m.decls {
                let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
                t.push_str(&format!("{:016x}\t{}\t{}\t{}\t{}\n", d.id.0, clean(&m.path), clean(&d.path), d.line, clean(&d.params.join(","))));
            }
        }
        std::fs::write(&p, t).map_err(|e| format!("cannot write {}: {e}", p.to_string_lossy()))?;
    }
    crate::prof::mark("v2: hints resolved");
    super::emit_c::set_async_inits(mods.iter().filter(|m| m.init_async).map(|m| hir::init_id(&m.path)).collect());
    // MIR building recurses once per nesting level of the source, like the compiler thread (src/main.rs COMPILER_STACK): with
    // more than one module (every program has the lib/js bootstrap module) it runs on pool threads, which need that stack too
    let progs: Vec<mir::Program> = deep_pool().install(|| mods.par_iter().map(mir::build_module).collect::<Result<_, _>>())?;
    crate::prof::mark("v2: MIR built");
    let mut funcs = Vec::new();
    let mut module_vars = Vec::new();
    let mut owner = rustc_hash::FxHashMap::default();
    let mut seen: rustc_hash::FxHashMap<hir::DeclId, usize> = rustc_hash::FxHashMap::default();
    for (i, p) in progs.into_iter().enumerate() {
        owner.extend(p.funcs.iter().map(|f| (f.id, i)).chain(p.module_vars.iter().map(|d| (*d, i))));
        for f in p.funcs {
            // a function lowered twice (the same synthetic function made at two places, e.g. pi's virtual_modules
            // export accessors) has the same content-addressed id: it is the same function, emitted once
            if let Some(&j) = seen.get(&f.id) {
                let g: &mir::Func = &funcs[j];
                if format!("{f:?}") != format!("{g:?}") {
                    return Err(format!("v2: two different functions named {} have the same id {:016x}", f.name, f.id.0));
                }
                continue;
            }
            seen.insert(f.id, funcs.len());
            funcs.push(f);
        }
        module_vars.extend(p.module_vars);
    }
    if opts.unbox && opts.modlocal {
        super::mir_modssa::run(&mut funcs);
    }
    funcs.par_iter_mut().filter(|f: &&mut mir::Func| f.gk == hir::GenKind::None).for_each(super::inline::simplify_phis);
    // (generators and async functions: only the parameters that pass a cell along, which mir_capval.rs needs to see through)
    if opts.capval {
        funcs.par_iter_mut().filter(|f: &&mut mir::Func| f.gk != hir::GenKind::None).for_each(super::inline::simplify_cell_phis);
    }
    // captured variables that cannot change once captured: by value (src/mir_capval.rs). On by default (off 12-09 08:20Z..
    // after the slot >= 32 shift bug, REPORT-v2gc2 "capval off"); TSN_V2_OPT=-capval turns it off
    if opts.capval {
        let st = super::mir_capval::run(&mut funcs);
        if std::env::var_os("TSN_V2_STATS").is_some() {
            eprintln!("v2 capval: {st:?}");
        }
    }
    let cells = super::mir_cells::Stores::new(&funcs);
    funcs.par_iter_mut().for_each(|f| super::mir_cells::run(f, &cells));
    borrow::check_annotations(mods, &funcs);
    // TSN_V2_OPT=assume (src/assume.rs): the assumption points
    super::assume::insert(&mut funcs);
    // opt seal: the program's patches of built-ins in plain sight (src/predict_seal.rs), for the solve and main
    predict::seal::set_table(if opts.seal { &funcs[..] } else { &[] }, mods);
    // Rewrite before the first solve. The new allocation sites and their joins must be
    // visible to prediction. Borrow checks and prototype patch discovery
    // above need the original literal (e.g. Object.assign on a prototype).
    let enabled = opts.sr && opts.alloc && !opts.stack && !opts.ek && super::mir_temps::on()
        && !super::acccount::on() && !super::esccount::on();
    let pea_sources = diagnostics.is_some().then(|| std::sync::Mutex::new(super::mir_pea::Sources::default()));
    if enabled && super::assume::mode() == super::assume::M::Off
        && !super::acccount::guard_on() && !super::acccount::origin_on()
        && !std::env::var("TSN_V2_PEA").is_ok_and(|v| v == "0")
    {
        let dump = std::env::var_os("TSN_V2_PEA_DUMP").is_some();
        let (arrays, records) = funcs.par_iter_mut().map(|f| super::mir_pea::run(f, dump, |f, lit| {
            if let Some(sources) = &pea_sources { sources.lock().unwrap().record(f, lit); }
        }))
            .reduce(|| (0, 0), |(a, r), (x, y)| (a + x, r + y));
        if std::env::var_os("TSN_V2_STATS").is_some() {
            eprintln!("v2 pea: {arrays} arrays, {records} records");
        }
    }
    let need_early_preds = std::env::var_os("TSN_V2_TYPES_STATS").is_some()
        || std::env::var_os("TSN_V2_REACH").is_some_and(|v| !v.is_empty())
        || super::types::may_drop_proven();
    let (mut preds, frozen) = if opts.any() && opts.inline && opts.calls && !need_early_preds {
        // Fast path: solve once, run callback specialization directly against solved facts, incrementally update
        // only the specialized copies and their callers, then run `finish_keep` once before inlining.
        match predict::solve_only(&funcs, roots, opts, &resolved) {
            Err(over) => (over, None),
            Ok(mut fz) => {
                let (copies, changed_callers) = super::inline::specialize_with(&mut funcs, &|fs, fi, _, fv| fz.direct_call_target(fs, opts, fi, fv));
                if !copies.is_empty() {
                    for (o, c) in &copies {
                        if let Some(&m) = owner.get(o) {
                            owner.insert(*c, m);
                        }
                    }
                    match predict::update_specialized(&funcs, fz, &copies, &changed_callers, &resolved) {
                        Ok(fz2) => {
                            fz = fz2;
                            predict::finish_keep(&funcs, fz, inits, opts, &resolved)
                        }
                        Err(over) => (over, None),
                    }
                } else {
                    predict::finish_keep(&funcs, fz, inits, opts, &resolved)
                }
            }
        }
    } else {
        let (mut preds, mut frozen) = predict::predict_keep(&funcs, roots, opts, &resolved);
        super::types::report(&funcs, &preds);
        super::reach_report::report(&funcs, inits, &preds)?;
        if super::types::drop_proven(&mut funcs, &preds) {
            preds.funcs = rustc_hash::FxHashMap::default();
            preds.clones = Vec::new();
            drop(frozen.take());
            (preds, frozen) = predict::predict_keep(&funcs, roots, opts, &resolved);
        }
        if opts.inline && opts.calls {
            let (copies, changed_callers) = super::inline::specialize_with(&mut funcs, &|fs, fi, dst, _| match preds.funcs.get(&fs[fi].id).and_then(|p| p.insts.get(&dst)) {
                Some(predict::IPred::Direct(d)) => Some(*d),
                _ => None,
            });
            if !copies.is_empty() {
                for (o, c) in &copies {
                    if let Some(&m) = owner.get(o) {
                        owner.insert(*c, m);
                    }
                }
                preds.funcs = rustc_hash::FxHashMap::default();
                preds.clones = Vec::new();
                (preds, frozen) = match frozen.take() {
                    Some(fz) => match predict::update_specialized(&funcs, fz, &copies, &changed_callers, &resolved) {
                        Ok(fz2) => predict::finish_keep(&funcs, fz2, inits, opts, &resolved),
                        Err(over) => (over, None),
                    },
                    None => predict::predict_keep(&funcs, roots, opts, &resolved),
                };
            }
        }
        (preds, frozen)
    };
    // inlining (src/inline.rs): proven small callees copied into their callers, then the program is predicted again
    // (incrementally from the facts before inlining: predict_inc.rs)
    let mut inlined: Vec<String> = Vec::new();
    let calls = std::mem::take(&mut preds.calls);
    let repeated = preds.repeated.take();
    let loop_callees = preds.loop_callees.take();
    if opts.inline && opts.calls {
        let kept = cold_proto_g(&mut preds, &funcs, false, repeated.as_ref(), loop_callees.as_ref(), opts.pic);
        let ids: Vec<hir::DeclId> = funcs.iter().map(|f| f.id).collect();
        let (f2, done, prov) = super::inline::inline_program(funcs, &preds);
        if std::env::var_os("TSN_V2_ARRCB_DEBUG").is_some() && !kept.is_empty() {
            // a kept site copied into another function by the inliner (its copy there is not expanded: the IC call)
            let mut lost = 0usize;
            for (fi, f) in f2.iter().enumerate() {
                for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
                    if let Some((oj, ov)) = prov.origin(fi as u32, i.dst)
                        && oj as usize != fi
                        && kept.contains(&(ids[oj as usize], ov))
                    {
                        lost += 1;
                        eprintln!("v2 arrcb: kept site of {} copied into {} (not expanded there)", f2[oj as usize].name, f.name);
                    }
                }
            }
            eprintln!("v2 arrcb: {} kept sites, {lost} copies of them in other functions", kept.len());
        }
        funcs = f2;
        inlined = done;
        if !inlined.is_empty() {
            // Free pre-inline predictions before allocating post-inline predictions to reduce peak RSS.
            preds.funcs = rustc_hash::FxHashMap::default();
            preds.clones = Vec::new();
            preds = match frozen {
                Some(fz) => predict::predict_again(&funcs, inits, fz, &prov, opts, &resolved),
                None => predict::predict(&funcs, roots, opts, &resolved),
            };
        }
    }
    if super::types::drop_proven(&mut funcs, &preds) {
        preds = predict::predict(&funcs, roots, opts, &resolved);
    }
    let _ = cold_proto_g(&mut preds, &funcs, true, repeated.as_ref(), loop_callees.as_ref(), opts.pic);
    super::heat::cold_arr_iter(&mut preds, &funcs, repeated.as_ref(), loop_callees.as_ref(), opts.pic);
    crate::prof::mark("v2: predictions");
    // escape analysis: object literals that never leave their frame go on the C stack (src/mir_escape.rs, design §12)
    if opts.stack {
        let (n, nf) = super::mir_escape::run(&funcs, &mut preds);
        if std::env::var_os("TSN_V2_STATS").is_some() {
            eprintln!("v2 stack: {n} literal sites in {nf} functions");
        }
        crate::prof::mark("v2: escape analysis");
    }
    // The full stack analysis is opt-in. The independent, bounded array
    // proof records its decisions in FuncPred.stack (part of the unit key).
    // Forge cannot lower a C-frame stack literal without falling back to C.
    #[cfg(feature = "forge")]
    let forge = emit_c::forge::on();
    #[cfg(not(feature = "forge"))]
    let forge = false;
    if opts.alloc && !opts.stack && !opts.ek && !forge && !super::acccount::on() && !super::esccount::on()
        && !std::env::var("TSN_V2_STACK_SCAN").is_ok_and(|v| v == "0")
    {
        let mut sites = 0;
        for f in &funcs {
            if let Some(p) = preds.funcs.get_mut(&f.id) {
                sites += super::mir_escape::stack_scans(f, p);
            }
        }
        if std::env::var_os("TSN_V2_STATS").is_some() {
            eprintln!("v2 stack: {sites} bounded array scans");
        }
    }
    // shared immutable empty object literal `{}` for read-only default options (src/mir_emptyobj.rs)
    {
        let (ns, nf) = super::mir_emptyobj::run(&funcs, &mut preds);
        if std::env::var_os("TSN_V2_STATS").is_some() {
            eprintln!("v2 emptyobj: {ns} sites in {nf} functions");
        }
    }
    let pea_sources = pea_sources.map(|s| s.into_inner().unwrap());
    let mut temps = 0;
    if enabled {
        let bindings = super::mir_temps::builtins(mods, &funcs);
        let local_sets = !super::acccount::guard_on() && !super::acccount::origin_on() && !std::env::var("TSN_V2_LOCAL_SET").is_ok_and(|v| v == "0");
        for f in &funcs {
            if let Some(p) = preds.funcs.get_mut(&f.id) {
                p.local_sets = local_sets && getter::plain(f, p)
                    && f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(&i.op, mir::Op::Global(k) if k == "Set")
                        && matches!(p.insts.get(&i.dst), Some(predict::IPred::GPin)));
                p.iter_literals = !forge && p.rest_iter && p.stack.is_empty() && !p.check && !p.dead_fn
                    && p.ctr_generic.is_none() && !f.is_init && f.gk == hir::GenKind::None
                    && f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, mir::Op::Prim(hir::Prim::GetIterator, _)));
                let (updates, mut notes) = super::mir_temps::analyze(f, p, &bindings, diagnostics.is_some());
                if let Some(sources) = &pea_sources { sources.annotate(f, &mut notes); }
                if !notes.is_empty() && let Some(map) = diagnostics.as_deref_mut() {
                    map.insert(f.id, notes);
                }
                temps += updates.values().filter(|x| matches!(x, predict::IPred::TempNew(..) | predict::IPred::TempPresent(_))).count();
                p.insts.extend(updates);
            }
        }
    }
    if std::env::var_os("TSN_V2_STATS").is_some() {
        eprintln!("v2 temps: {temps} sites ({})", if enabled { "enabled" } else { "disabled" });
    }
    let inline_predicates = predict::budget_predicates(&mut preds, &funcs);
    let layout = super::emit_c::layout::Calls { inline_predicates, inits: funcs.iter().filter(|f| f.is_init).map(|f| f.id).collect(), calls };
    if std::env::var_os("TSN_V2_DUMP").is_some() {
        for f in &funcs {
            eprintln!("{}", mir::print(f));
        }
    }
    if std::env::var("TSN_V2_DUMP").is_ok_and(|v| v == "pred") {
        for f in &funcs {
            if let Some(p) = preds.funcs.get(&f.id) {
                eprintln!("{}", p.dump(f));
            }
        }
    }
    // the throws summary (decision §8.1): whole program, before the per-function stage
    let nothrow = mir::nothrow_funcs(&funcs, &|f, i| super::lir_pure::mir_pure_prog(&preds, f, i));
    crate::prof::mark("v2: throws summary");
    super::re_pred::install(&funcs);
    // (the patterns the module inits build: src/re_eval.rs)
    if super::re_pred::on() {
        // (best effort all the way: an evaluation that fails predicts nothing)
        let texts = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::re_eval::predict(&funcs, inits))).unwrap_or_default();
        super::re_pred::set_texts(texts);
        crate::prof::mark("v2: init patterns");
    }
    for c in &preds.clones {
        super::heat::alias(c.id, c.orig);
    }
    if enabled && !forge && !std::env::var("TSN_V2_STACK_GETTER").is_ok_and(|v| v == "0") {
        getter::plan(&funcs, &mut preds, &nothrow);
    }
    if enabled && !forge && !std::env::var("TSN_V2_BORROW").is_ok_and(|v| v == "0") {
        borrow::plan(&funcs, &mut preds, &nothrow);
    }
    Ok(PreparedMir { funcs, module_vars, owner, preds, nothrow, repeated, loop_callees, inlined, layout, resolved })
}

/// Lower the HIR modules' functions to optimized LIR for `tsn audit` (skips C emission, unit cache, modeval, and Forge).
pub fn audit_lir(mods: &[hir::Module], roots: &predict::Roots, opts: predict::Opts, hint_files: &hints::Hints, report_temps: bool) -> Result<AuditLir, String> {
    let mut temps = rustc_hash::FxHashMap::default();
    let prep = prepare_mir(mods, roots, opts, hint_files, report_temps.then_some(&mut temps))?;
    let PreparedMir { funcs, owner, preds, nothrow, repeated, loop_callees, .. } = prep;
    let none: Vec<FuncPred> = funcs.iter().map(FuncPred::none).collect();
    let once = |d: hir::DeclId| repeated.as_ref().is_some_and(|r| !r.contains(&d));
    let heat = |d: hir::DeclId| {
        let st = super::heat::static_func(!once(d), loop_callees.as_ref().is_some_and(|r| r.contains(&d)));
        super::heat::record_static(d, st);
        match super::heat::func(d, st).0 {
            super::heat::Heat::Cold => 0,
            super::heat::Heat::Warm => 1,
            super::heat::Heat::Hot => 2,
        }
    };
    let mut out: Vec<AuditFunc> = funcs
        .par_iter()
        .zip(none.par_iter())
        .map(|(f, n)| {
            let (l, strs) = lower_fn(f, preds.funcs.get(&f.id).unwrap_or(n), &nothrow, heat(f.id));
            AuditFunc { lir: l, strs, module: owner.get(&f.id).copied().unwrap_or(0), clone_of: None }
        })
        .collect();
    let clones: Vec<(mir::Func, &FuncPred, u8, hir::DeclId, usize)> = preds
        .clones
        .iter()
        .filter_map(|c| {
            funcs.iter().find(|f| f.id == c.orig).map(|f| {
                (
                    mir::Func { id: c.id, name: f.name.clone(), ..f.clone() },
                    &c.pred,
                    heat(c.orig),
                    c.orig,
                    owner.get(&c.orig).copied().unwrap_or(0),
                )
            })
        })
        .collect();
    out.extend(
        clones
            .par_iter()
            .map(|(f, p, h, orig, m)| {
                let (l, strs) = lower_fn(f, p, &nothrow, *h);
                AuditFunc { lir: l, strs, module: *m, clone_of: Some(*orig) }
            })
            .collect::<Vec<_>>(),
    );
    if report_temps {
        for (f, af) in funcs.iter().zip(&out) {
            if !preds.funcs.get(&f.id).is_some_and(|p| p.local_sets || p.iter_literals || !p.getters.is_empty() || !p.borrows.is_empty() || p.borrow_set.is_some()) { continue; }
            for (b, depth) in af.lir.blocks.iter().zip(super::audit::lir_loop_depth(&af.lir)) {
                for i in &b.insts {
                    if matches!(i.op, lir::LOp::Opt(super::lir_opt::OOp::SmallSetNew(..))) {
                        use super::mir_temps::{Kind, Note};
                        temps.entry(f.id).or_default().push(Note { site: i.src, at: i.src, depth, kind: Kind::LocalSet, reason: None });
                    }
                    if matches!(i.op, lir::LOp::Opt(super::lir_opt::OOp::GetterStk(..))) {
                        use super::mir_temps::{Kind, Note};
                        temps.entry(f.id).or_default().push(Note { site: i.src, at: i.src, depth, kind: Kind::Getter, reason: None });
                    }
                    if matches!(i.op, lir::LOp::Opt(super::lir_opt::OOp::NewArrStk(..))) {
                        use super::mir_temps::{Kind, Note};
                        // The MIR pass rejected this use for scalar slots. Report only
                        // the final storage decision, once per copy at this location.
                        let notes = temps.entry(f.id).or_default();
                        let kind = borrow::kind(&af.lir, i.dst);
                        let result = Note { site: i.src, at: i.src, depth, kind, reason: None };
                        let old = notes.iter_mut()
                            .filter(|n| n.site == i.src && n.kind == Kind::Array && n.reason.is_some())
                            .min_by_key(|n| n.depth.abs_diff(depth));
                        if let Some(n) = old { *n = result; } else { notes.push(result); }
                    }
                }
            }
        }
    }
    crate::prof::mark("v2: audit LIR lowered");
    Ok(AuditLir { temps, funcs: out, hinted_clones: preds.clones.len(), rcon_stats: preds.rcon_stats })
}

/// Lower the HIR modules' functions to C units, in parallel. Prints cache statistics when $TSN_V2_STATS is set.
/// `roots`: the ordered module inits and any host calls. `opts`: the optimizations (TSN_V2_OPT); `hint_files`: AGO hints.
/// Also returns the module (index into `mods`) each function and module variable comes from (split emission,
/// emit_c_split.rs; a hinted clone belongs to its original's module), and what emit_c_layout.rs orders the code by.
pub fn units(mods: &[hir::Module], roots: &predict::Roots, opts: predict::Opts, hint_files: &hints::Hints, mut cycles: super::modeval::Cycles) -> Result<(Vec<Unit>, Vec<hir::DeclId>, rustc_hash::FxHashMap<hir::DeclId, usize>, super::modeval::Image, super::emit_c::layout::Calls), String> {
    let inits = &roots.inits;
    let PreparedMir { funcs, module_vars, mut owner, preds, nothrow, repeated, loop_callees, inlined, layout, resolved } = prepare_mir(mods, roots, opts, hint_files, None)?;
    let none: Vec<FuncPred> = funcs.iter().map(FuncPred::none).collect();
    let dir = cache_dir();
    let once = |d: hir::DeclId| repeated.as_ref().is_some_and(|r| !r.contains(&d));
    // the static estimate, or the hint (src/heat.rs; TSN_V2_AGO=-heat: static only)
    let heat = |d: hir::DeclId| {
        let st = super::heat::static_func(!once(d), loop_callees.as_ref().is_some_and(|r| r.contains(&d)));
        super::heat::record_static(d, st);
        match super::heat::func(d, st).0 {
            super::heat::Heat::Cold => 0,
            super::heat::Heat::Warm => 1,
            super::heat::Heat::Hot => 2,
        }
    };
    let units: Vec<Result<(Unit, bool), String>> = funcs.par_iter().zip(none.par_iter()).map(|(f, n)| unit(f, preds.funcs.get(&f.id).unwrap_or(n), dir.as_ref(), &nothrow, heat(f.id))).collect();
    let errs: Vec<&String> = units.iter().filter_map(|u| u.as_ref().err()).collect();
    if !errs.is_empty() {
        let more = if errs.len() > 20 { format!("\n({} functions in all)", errs.len()) } else { String::new() };
        return Err(format!("{}{more}", errs.iter().take(20).map(|e| e.as_str()).collect::<Vec<_>>().join("\n")));
    }
    let mut out: Vec<(Unit, bool)> = units.into_iter().collect::<Result<_, _>>()?;
    crate::prof::mark("v2: units (LIR + C)");
    // AGO-hinted clones: the function's MIR under the clone's id, specialized with the clone's predictions
    let clones: Vec<(mir::Func, &FuncPred, u8)> = preds
        .clones
        .iter()
        .filter_map(|c| funcs.iter().find(|f| f.id == c.orig).map(|f| (mir::Func { id: c.id, name: format!("{} (hinted)", f.name), ..f.clone() }, &c.pred, heat(c.orig))))
        .collect();
    out.extend(clones.par_iter().map(|(f, p, o)| unit(f, p, dir.as_ref(), &nothrow, *o)).collect::<Result<Vec<_>, _>>()?);
    super::lir_verify::link_check(&out.iter().map(|u| &u.0).collect::<Vec<_>>())?;
    for c in &preds.clones {
        if let Some(&m) = owner.get(&c.orig) {
            owner.insert(c.id, m);
        }
    }
    if std::env::var_os("TSN_V2_STATS").is_some() {
        let hits = out.iter().filter(|u| u.1).count();
        eprintln!("v2: {} functions, {} from cache", out.len(), hits);
        eprintln!("v2 predictions: {:?}", preds.stats);
        eprintln!("v2: {} call sites inlined", inlined.len());
        eprintln!("v2: {} functions no loop runs", funcs.iter().filter(|f| once(f.id)).count());
        eprintln!("v2: {} functions a loop calls directly", funcs.iter().filter(|f| heat(f.id) == 2).count());
        if std::env::var("TSN_V2_STATS").is_ok_and(|v| v == "inline") {
            for l in &inlined {
                eprintln!("v2 inline: {l}");
            }
        }
        let (hh, hw, hc) = super::heat::hinted_count();
        eprintln!("v2 hints: {} files, {} items, {hh} hot / {hw} warm / {hc} cold functions, {} matched by name only, {} ignored", hint_files.files.len(), hint_files.items.len(), resolved.fuzzy, resolved.ignored.len());
        for n in hint_files.notes.iter().chain(preds.hint_notes.iter()).chain(resolved.ignored.iter()) {
            eprintln!("v2 hint: {n}");
        }
    }
    // static modules (modeval.rs, design §10.2): evaluated on the final MIR; their init units are not emitted
    let typed: std::collections::BTreeMap<hir::DeclId, LTy> = out.iter().flat_map(|u| u.0.mods.iter().copied()).collect();
    let lit = |f: hir::DeclId, v: u32| match preds.funcs.get(&f).and_then(|p| p.insts.get(&v)) {
        _ if preds.funcs.get(&f).is_some_and(|p| p.pins.contains(&v)) => Some(super::modeval::Lit::Pin),
        Some(predict::IPred::NewLit(sh)) => Some(super::modeval::Lit::Shape(sh.clone())),
        Some(predict::IPred::NewArrF64) => Some(super::modeval::Lit::ArrF64),
        _ => None,
    };
    cycles.lexical = mods.iter().flat_map(|m| m.lexical.iter().copied()).collect();
    let img = super::modeval::evaluate(&funcs, inits, &owner, &cycles, &typed, &lit);
    out.retain(|u| !img.is_static(u.0.id));
    if std::env::var_os("TSN_V2_STATS").is_some() {
        let (s, n) = super::modeval::stats(&img, inits);
        eprintln!("v2: {s} of {n} modules static");
        if std::env::var("TSN_V2_STATS").is_ok_and(|v| v == "static") {
            let mut w: Vec<(&String, &usize)> = img.why.iter().collect();
            w.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            for (k, c) in w {
                eprintln!("v2 static: {c:6} stopped at {k}");
            }
            // every init (tools/pi/v2-modinit.sh joins these with sizes and startup costs)
            for i in inits {
                let why = if img.is_static(*i) { "static" } else { img.why_init.get(i).map_or("?", |s| s.as_str()) };
                eprintln!("v2 static-init\t{:016x}\t{}\t{why}", i.0, owner.get(i).and_then(|m| mods.get(*m)).map_or("?", |m| m.path.as_str()));
            }
        }
    }
    Ok((out.into_iter().map(|u| u.0).collect(), module_vars, owner, img, layout))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unit_roundtrip() {
        let u = Unit {
            id: hir::DeclId(7),
            name: "f".into(),
            nparams: 2,
            construct: true,
            plain_ctor: true,
            inst_hint: 3,
            length: 1,
            ptys: vec![LTy::F64, LTy::V],
            rty: LTy::I32,
            shapes: vec![Shape { cap: 3, keys: vec!["a".into(), "b".into()] }],
            mods: vec![(hir::DeclId(9), LTy::I32)],
            strings: vec!["a".into(), "".into(), "é\n".into()],
            lines: vec![
                super::super::emit_c::srcpos::SrcLine { url: "/a.ts".into(), line: 3, text: hir::LineText::new("  throw new Error(x);") },
                super::super::emit_c::srcpos::SrcLine { url: "".into(), line: 0, text: hir::LineText::new("") },
            ],
            text: "x;\n".into(),
            entry_text: "TsnV e_1(TsnFn2 *self, int argc, const TsnV *argv, TsnV nt_) { return tsn_v_undef; }\n".into(),
            assumed: crate::lir_verify::Assumed { calls: vec![(hir::DeclId(5), vec![LTy::I64, LTy::V], LTy::F64)], mods: vec![(hir::DeclId(9), LTy::I32)] },
            mod_seqs: vec![],
            fnsyms: vec![],
        };
        assert_eq!(decode(&encode(&u)), Some(u));
    }
}

/// Guarded array-method copies (IPred::ProtoG, docs/REPORT-v2static.md) only where they pay, within a code-size budget:
///   - a candidate is a hot call site (src/heat.rs `block`) inside a loop, or anywhere in a small function (≤ ARRCB_SMALL:
///     the method is most of its work) that a loop calls directly or an AGO hint says hot, whose callback is made at the
///     site and small enough to be inlined into the copy (inline.rs `arrcb_callback`);
///   - at most `max(ARRCB_MIN, program size / ARRCB_PER)` copies (a copy is ~2 KB of .text: pi, 1.7M MIR instructions, gets
///     ~42, +0.1% .text; the 18 libraries are below 40K instructions: 24), deeper loops first, then smaller functions.
/// Every other site, and after inlining every site left (`last`), calls the lib method through the prototype-chain IC
/// (IPred::ProtoIC; a ProtoG left to the emitter would be the generic [[Call]] with no IC: date-fns was 2-4% slower with
/// arrcb because of that). `TSN_V2_ARRCB_OOL=1`: those sites call the lib method directly when the loaded method is it
/// (IPred::ProtoDirect; measured: no faster, pi .text +0.47%).
/// Knobs: `TSN_V2_ARRCB=fn|loop|site` (the earlier rules), `TSN_V2_ARRCB_SMALL`, `TSN_V2_ARRCB_BUDGET=<copies>`,
/// `TSN_V2_ARRCB_SKIP=f,g` (no copy in the functions named f or g, to find the copy behind a difference),
/// `TSN_V2_ARRCB_DEBUG=1` (each site and the decision).
const ARRCB_SMALL: usize = 80;
const ARRCB_MIN: usize = 24;
const ARRCB_PER: usize = 40000;
fn cold_proto_g(preds: &mut predict::Predictions, funcs: &[mir::Func], last: bool, repeated: Option<&rustc_hash::FxHashSet<hir::DeclId>>, loop_callees: Option<&rustc_hash::FxHashSet<hir::DeclId>>, pic: bool) -> rustc_hash::FxHashSet<(hir::DeclId, mir::ValId)> {
    static MODE: OnceLock<String> = OnceLock::new();
    static SKIP: OnceLock<Vec<String>> = OnceLock::new();
    let mode = MODE.get_or_init(|| std::env::var("TSN_V2_ARRCB").unwrap_or_default());
    let skip = SKIP.get_or_init(|| std::env::var("TSN_V2_ARRCB_SKIP").map(|v| v.split(',').map(str::to_string).filter(|x| !x.is_empty()).collect()).unwrap_or_default());
    let env_n = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
    let small = env_n("TSN_V2_ARRCB_SMALL").unwrap_or(ARRCB_SMALL);
    let ool = std::env::var("TSN_V2_ARRCB_OOL").is_ok_and(|v| v == "1");
    let debug = !last && std::env::var_os("TSN_V2_ARRCB_DEBUG").is_some();
    let rest: rustc_hash::FxHashMap<hir::DeclId, bool> = funcs.iter().map(|f| (f.id, f.rest)).collect();
    let fheat = |d: hir::DeclId| {
        let st = super::heat::static_func(repeated.is_none_or(|r| r.contains(&d)), loop_callees.is_some_and(|r| r.contains(&d)));
        super::heat::func(d, st).0
    };
    let size = |f: &mir::Func| f.blocks.iter().map(|b| b.insts.len() + 1).sum::<usize>();
    // the candidates: (loop depth, function size, function, value)
    let mut cands: Vec<(u32, usize, hir::DeclId, mir::ValId)> = Vec::new();
    if !last {
        let fidx: rustc_hash::FxHashMap<hir::DeclId, u32> = funcs.iter().enumerate().map(|(i, f)| (f.id, i as u32)).collect();
        for f in funcs {
            let Some(fp) = preds.funcs.get(&f.id) else { continue };
            if !fp.insts.values().any(|p| matches!(p, predict::IPred::ProtoG(_))) || skip.iter().any(|x| *x == f.name) {
                continue;
            }
            let h = fheat(f.id);
            let depth = predict::loop_depth(f);
            let fsize = size(f);
            for (bi, b) in f.blocks.iter().enumerate() {
                for i in &b.insts {
                    if !matches!(fp.insts.get(&i.dst), Some(predict::IPred::ProtoG(_))) {
                        continue;
                    }
                    let hot = super::heat::block(f.id, h, depth[bi]) == super::heat::Heat::Hot;
                    let ok = match mode.as_str() {
                        "fn" => h == super::heat::Heat::Hot,
                        "loop" => depth[bi] >= 1 && hot,
                        "site" => hot,
                        _ => hot && (depth[bi] >= 1 || fsize <= small),
                    };
                    let cb = (ok || debug) && super::inline::arrcb_callback(f, i, &fidx, funcs);
                    let ok = ok && cb;
                    if debug {
                        eprintln!("v2 arrcb: {} depth {} size {} heat {:?} callback {}: {}", f.name, depth[bi], fsize, h, if cb { "literal" } else { "other" }, if ok { "candidate" } else { "IC" });
                    }
                    if ok {
                        cands.push((depth[bi], fsize, f.id, i.dst));
                    }
                }
            }
        }
        let total: usize = funcs.iter().map(size).sum();
        let budget = env_n("TSN_V2_ARRCB_BUDGET").unwrap_or(ARRCB_MIN.max(total / ARRCB_PER));
        cands.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
        if debug {
            eprintln!("v2 arrcb: candidates {} (in a loop {}), budget {budget}", cands.len(), cands.iter().filter(|c| c.0 >= 1).count());
        }
        cands.truncate(budget);
        if debug {
            eprintln!("v2 arrcb: program {} functions, size {}, budget {budget}, copies {}", funcs.len(), total, cands.len());
        }
    }
    let keep: rustc_hash::FxHashSet<(hir::DeclId, mir::ValId)> = cands.iter().map(|c| (c.2, c.3)).collect();
    for (d, fp) in preds.funcs.iter_mut() {
        let left: Vec<(mir::ValId, hir::DeclId)> = fp.insts.iter().filter_map(|(v, p)| if let predict::IPred::ProtoG(t) = p { (!keep.contains(&(*d, *v))).then_some((*v, *t)) } else { None }).collect();
        for (v, t) in left {
            if pic && ool && rest.get(&t) == Some(&false) {
                fp.insts.insert(v, predict::IPred::ProtoDirect(t));
            } else if pic {
                fp.insts.insert(v, predict::IPred::ProtoIC);
            } else {
                fp.insts.remove(&v);
            }
        }
    }
    keep
}
