//! MIR inlining (w-v2inl): a call whose target is proven (a `CallDirect`, or a `Call` / `CallMethod` the predictions
//! turned into `IPred::Direct`) is replaced by a copy of the callee's MIR when the callee is small. The program is then
//! predicted again, so the analyses that are intraprocedural (scalar replacement, integer ranges) see across the call.
//!
//! MIR semantics are unchanged: the copy is the callee's body with
//!   - `Param(i)` → the i-th argument (undefined when missing), `This` → the call's this value (undefined for `CallDirect`
//!     and `Call`, the receiver for `CallMethod`), `NewTarget` → undefined ([[Call]]), `EnvCell(i)` → the i-th cell of the
//!     closure (only when the callee value is a `MakeClosure` in the caller, or the callee captures nothing);
//!   - `Return(v)` → a jump to the continuation block, whose parameter is the call's value;
//!   - exception edges out of the callee (`Exc::Ret`, `Throw` out of the function) → the call's own exception edge; the
//!     callee's handlers become blocks of the caller. A block is split after every instruction that gets an edge to a
//!     handler, as the builder does (the handler sees the values before the instruction);
//!   - `CallMethod`: the method is still loaded ([[Get]], as the call would) before the body runs.
//! Source locations of the callee's instructions travel with them (offsets that clash with the caller's are renumbered).
//!
//! Not inlined: generators / async functions, rest parameters, constructors and module inits, callees in the caller's own
//! call-graph cycle (recursion: unrolling limit 0), callees larger than `MAX_CALLEE` (`MAX_CALLEE_LIT` when every return is a
//! fresh object literal), callers past `MAX_CALLER`.
//! Decisions are a pure function of the callee's MIR (after its own inlining: callees are processed first, bottom-up over
//! the call graph's SCCs) and the call site (the caller's predictions and size): no global state, deterministic.
use super::hir::{BinOp, DeclId, FnKind, GenKind};
use super::mir::{self, Block, BlockId, Const, Exc, Func, Inst, MTy, Op, Term, ValId};
use super::predict::{self, IPred, Predictions};
use rustc_hash::FxHashMap;

#[path = "inline_fold.rs"]
pub(super) mod fold;
#[path = "inline_spec.rs"]
mod spec;
pub use spec::{specialize, specialize_with};

/// Largest callee (instructions + blocks, after its own inlining) copied into a caller.
pub const MAX_CALLEE: usize = 48;
/// Largest loop-free callee inlined at a call site inside a loop: removes the call so the loop can take a fast copy.
pub const MAX_CALLEE_LOOP: usize = 96;
/// Largest small loop-containing static helper (few callers, non-escaping) inlined at an unguarded loop call site.
pub const MAX_CALLEE_LOOP_CYCLIC: usize = 64;
/// Largest single-caller non-escaping static helper inlined at an unguarded loop call site: zero net code growth because
/// the standalone callee becomes dead, and removing the call lets `emit_c_fast` hoist TypedArray/DataView/global guards
/// out of the caller's loop.
pub const MAX_CALLEE_SINGLE_LOOP: usize = 400;
/// Largest callee whose every return is a fresh object literal: inlining it lets scalar replacement remove the object.
pub const MAX_CALLEE_LIT: usize = 200;
/// Largest callee at a call site that passes a function made right there (a closure / function object: `xs.map(x => …)`,
/// `apply(f)`): inlining the higher-order callee makes the callback's call site direct, so it is inlined in turn.
pub const MAX_CALLEE_HO: usize = 160;
/// Rounds of inlining the call sites that appear in inlined copies (a callback called by an inlined callee).
const ROUNDS: usize = 4;
/// A caller stops receiving copies past this size.
pub const MAX_CALLER: usize = 6000;

pub(super) fn size(f: &Func) -> usize {
    f.blocks.iter().map(|b| b.insts.iter().filter(|i| !matches!(i.op, Op::TypeChk(..))).count() + 1).sum()
}

/// Whole-program static call statistics for inlining decisions (computed once before bottom-up inlining).
struct CallStats {
    /// Total `CallDirect` sites targeting each function index.
    direct_calls: Vec<usize>,
    /// True if the function's object/closure is ever materialized (`FuncObj`, `MakeClosure`, `EvalMods`),
    /// meaning it may be exported, escaped, or called indirectly.
    used_as_val: Vec<bool>,
}

impl CallStats {
    fn new(funcs: &[Func], fidx: &FxHashMap<DeclId, u32>) -> Self {
        let mut direct_calls = vec![0usize; funcs.len()];
        let mut used_as_val = vec![false; funcs.len()];
        for f in funcs {
            for b in &f.blocks {
                for i in &b.insts {
                    match &i.op {
                        Op::CallDirect(d, _) => {
                            if let Some(&t) = fidx.get(d) {
                                direct_calls[t as usize] += 1;
                            }
                        }
                        Op::FuncObj(d) | Op::MakeClosure(d, _) => {
                            if let Some(&t) = fidx.get(d) {
                                used_as_val[t as usize] = true;
                            }
                        }
                        Op::EvalMods(steps) => {
                            for s in steps {
                                if let Some(&t) = fidx.get(&s.func) {
                                    used_as_val[t as usize] = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Self { direct_calls, used_as_val }
    }
}

/// Can `f`'s body run in place of a [[Call]] of it at site `s` of `caller`?
fn inlinable(f: &Func, s: &Site, caller: &Func, stats: &CallStats) -> bool {
    let in_loop = s.in_loop(caller);
    let direct_only = s.guard.is_none() && !stats.used_as_val[s.callee as usize];
    let ncalls = stats.direct_calls[s.callee as usize];
    let limit = if s.higher_order(caller) {
        MAX_CALLEE_HO
    } else if returns_literal(f) || (direct_only && ncalls == 1 && size(f) <= MAX_CALLEE_LIT
        && caller.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, Op::Truthy(x) | Op::IsNullish(x) if x == s.dst))
        && returns_optional_record(f)) {
        MAX_CALLEE_LIT
    } else if in_loop && direct_only && ncalls == 1 {
        MAX_CALLEE_SINGLE_LOOP
    } else if in_loop && is_acyclic(f) {
        MAX_CALLEE_LOOP * super::assume::inline_x()
    } else if in_loop && direct_only && ncalls <= 4 {
        MAX_CALLEE_LOOP_CYCLIC * super::assume::inline_x()
    } else {
        MAX_CALLEE * super::assume::inline_x()
    };
    // A small helper returning the same indexed parameter can separate a
    // producer from its final consumer. Expose that flow to the slot checker.
    let limit = if direct_only && ncalls == 1 && limit < MAX_CALLEE_LOOP
        && size(f) > limit && size(f) <= MAX_CALLEE_LOOP
        && caller.blocks.iter().flat_map(|b| &b.insts).any(|i| match &i.op {
            Op::CallDirect(_, args) => args.contains(&s.dst),
            Op::GetElem(o, _) | Op::GetProp(o, _) => *o == s.dst,
            _ => false,
        })
        && f.blocks.iter().any(|b| matches!(b.term, Term::Return(v) if matches!(op_of(f, v), Some(Op::Param(_)))
            && f.blocks.iter().flat_map(|q| &q.insts).any(|i| matches!(i.op, Op::SetElem(o, ..) if o == v)))) {
        MAX_CALLEE_LOOP
    } else { limit };
    // AGO heat (src/heat.rs): a hinted hot caller takes twice the copies, a hinted cold one or a hinted cold callee only
    // the smallest (accessors)
    let limit = super::heat::inline_limit(caller.id, f.id, limit);
    f.gk == GenKind::None
        && !f.is_init
        && matches!(f.kind, FnKind::Normal | FnKind::Arrow | FnKind::Method)
        && size(f) <= limit
        && f.blocks.iter().all(|b| !matches!(b.term, Term::Yield { .. } | Term::Await { .. }))
        && predict::cond_wrap_of(f).is_none()
}

/// Expose a private helper's optional record to the checked local-slot pass.
/// The inlining decision stays the same when slot replacement is disabled.
fn returns_optional_record(f: &Func) -> bool {
    let mut literal = false;
    let mut absent = false;
    for b in &f.blocks {
        if let Term::Return(v) = b.term {
            match b.insts.last().filter(|i| i.dst == v).map(|i| &i.op) {
                Some(Op::NewObj(ks, _)) if (1..=8).contains(&ks.len()) => literal = true,
                Some(Op::Const(Const::Null | Const::Undef)) => absent = true,
                _ => return false,
            }
        }
    }
    literal && absent
}

/// Every `return` of `f` returns an object literal made in `f` (the record-returning functions scalar replacement wants).
fn returns_literal(f: &Func) -> bool {
    let mut lit = rustc_hash::FxHashSet::default();
    for b in &f.blocks {
        for i in &b.insts {
            if let Op::NewObj(keys, _) = &i.op
                && !keys.is_empty()
                && keys.len() <= 32
            {
                lit.insert(i.dst);
            }
        }
    }
    let mut any = false;
    for b in &f.blocks {
        if let Term::Return(v) = b.term {
            if !lit.contains(&v) {
                return false;
            }
            any = true;
        }
    }
    any
}

/// `__tsn2_js_fnis_<id hex>(f)`: true when f is a function whose code is that of the function with that id (the C is
/// `tsn2p_isfnc(f, e_<id hex>)`, emit_c.rs; predict_lib.rs: a boolean, nothing escapes)
pub const FNIS: &str = "__tsn2_js_fnis_";

fn keep_guard() -> bool {
    std::env::var_os("TSN_V2_INLINE_GUARD").is_some()
}

/// A call site to inline: the call's value, the callee, its closure cells (None: the callee captures nothing), and for a
/// method the prediction only guesses (`IPred::Proto`): the module variable holding the expected methods and the key.
struct Site {
    dst: ValId,
    callee: u32,
    cells: Option<Vec<ValId>>,
    guard: Option<Guard>,
}

/// How a guessed call target is checked before its copy runs.
enum Guard {
    /// the loaded method is the member `.1` of the methods object held by module variable `.0` (IPred::Proto)
    Holder(DeclId, String),
    /// the loaded method is a function whose code is `.0`'s (IPred::ProtoG: the native `__tsn2_js_fnis_<id>`)
    Code(DeclId),
    /// `a.map(f);` with the result never read: the copy is the lib's `forEach`, run when the loaded method's code is
    /// `.0`'s (the lib's `map`) and ArraySpeciesCreate of the receiver would be ArrayCreate without running program code
    /// (`__tsn2_js_fnis_<id>(m, o)`: tsn2p_isfnc && tsn2_arr_species_plain) — the same calls of the callback in the same
    /// order, and the array map would fill is one nobody sees (as tsn2_call_unused does out of line, rt/tsn2_js.h)
    MapUnused(DeclId),
    /// a contract call of a function with a generic body too (predict_rcon.rs `generic_contracts`): the copy goes into the
    /// MIR both bodies share, so it runs only when the loaded method is the contract's target (as Code)
    Ctr(DeclId),
    /// the loaded method is probably `.0` (IPred::ProtoDirect: by its name, predict_names.rs), a small function: as Code
    Named(DeclId),
}

/// The largest function copied behind a test at a call that only guesses it by name (`TSN_V2_INLINE_NAMED`; 0: none)
fn pd_max() -> usize {
    static X: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *X.get_or_init(|| std::env::var("TSN_V2_INLINE_NAMED").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// `TSN_V2_MAPUNUSED=0`: an inlined `map` whose result is not read stays a copy of `map`.
pub fn map_unused_on() -> bool {
    std::env::var("TSN_V2_MAPUNUSED").map_or(true, |v| v != "0")
}

/// Value `d` of `f` is read nowhere (no operand, terminator or handler argument).
fn value_unused(f: &Func, d: ValId) -> bool {
    let exc_uses = |e: &Exc| matches!(e, Exc::To(_, a) if a.contains(&d));
    f.blocks.iter().all(|b| {
        b.insts.iter().all(|i| !predict::operands(&i.op).contains(&d) && !exc_uses(&i.exc))
            && match &b.term {
                Term::Branch(c, _, xs, _, ys) => *c != d && !xs.contains(&d) && !ys.contains(&d),
                Term::Jump(_, xs) => !xs.contains(&d),
                Term::Return(x) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } => *x != d,
                Term::Throw(x, e, ..) => *x != d && !exc_uses(e),
                Term::Unreachable => true,
            }
    })
}

/// The lib's `forEach` next to its `map` (function index `t`, lib/js/array.ts): the functions of those names whose bodies
/// start with `__tsn2_js_this(this, "map")` / `__tsn2_js_this(this, "forEach")` (lib functions have no source locations).
fn lib_foreach(funcs: &[Func], t: u32) -> Option<u32> {
    let m = &funcs[t as usize];
    if m.name != "map" || !lib_this(m, "map") {
        return None;
    }
    funcs.iter().position(|g| g.name == "forEach" && g.nparams == m.nparams && g.ncaptures == 0 && lib_this(g, "forEach")).map(|x| x as u32)
}

/// `f`'s first block calls `__tsn2_js_this(_, name)` (Array.prototype methods of lib/js/array.ts)
fn lib_this(f: &Func, name: &str) -> bool {
    let Some(b) = f.blocks.first() else { return false };
    let is_name = |v: ValId| b.insts.iter().any(|i| i.dst == v && matches!(&i.op, Op::Const(crate::mir::Const::Str(s)) if s == name));
    b.insts.iter().any(|i| matches!(&i.op, Op::Native(n, a) if n == "__tsn2_js_this" && a.len() == 2 && is_name(a[1])))
}

impl Site {
    /// Does the call pass a function made in the caller (a closure or function object)?
    fn higher_order(&self, caller: &Func) -> bool {
        let Some(call) = caller.blocks.iter().flat_map(|b| b.insts.iter()).find(|i| i.dst == self.dst) else { return false };
        let args: &[ValId] = match &call.op {
            Op::CallDirect(_, a) | Op::Call(_, _, a) | Op::CallMethod(_, _, a, _) => a,
            _ => return false,
        };
        caller.blocks.iter().flat_map(|b| b.insts.iter()).any(|i| args.contains(&i.dst) && matches!(i.op, Op::MakeClosure(..) | Op::FuncObj(_)))
    }
    /// Is the call inside a loop (cycle) of the caller?
    fn in_loop(&self, caller: &Func) -> bool {
        let Some(start) = caller.blocks.iter().position(|b| b.insts.iter().any(|i| i.dst == self.dst)) else { return false };
        let mut seen = vec![false; caller.blocks.len()];
        let mut stack: Vec<usize> = Vec::new();
        let push_succs = |bi: usize, st: &mut Vec<usize>| match &caller.blocks[bi].term {
            Term::Jump(t, _) => st.push(*t as usize),
            Term::Branch(_, t, _, e, _) => {
                st.push(*t as usize);
                st.push(*e as usize);
            }
            _ => {}
        };
        push_succs(start, &mut stack);
        while let Some(u) = stack.pop() {
            if u == start {
                return true;
            }
            if u < seen.len() && !seen[u] {
                seen[u] = true;
                push_succs(u, &mut stack);
            }
        }
        false
    }
}

/// Does `f`'s CFG have no cycles (no loops)?
fn is_acyclic(f: &Func) -> bool {
    let n = f.blocks.len();
    let mut state = vec![0u8; n]; // 0 unvisited, 1 visiting, 2 done
    let mut stack: Vec<(usize, bool)> = Vec::new();
    for s in 0..n {
        if state[s] != 0 {
            continue;
        }
        stack.push((s, false));
        while let Some((u, exit)) = stack.pop() {
            if exit {
                state[u] = 2;
                continue;
            }
            if state[u] == 2 {
                continue;
            }
            state[u] = 1;
            stack.push((u, true));
            let succs: [Option<usize>; 2] = match &f.blocks[u].term {
                Term::Jump(t, _) => [Some(*t as usize), None],
                Term::Branch(_, t, _, e, _) => [Some(*t as usize), Some(*e as usize)],
                _ => [None, None],
            };
            for v in succs.into_iter().flatten() {
                if v < n {
                    if state[v] == 1 {
                        return false;
                    }
                    if state[v] == 0 {
                        stack.push((v, false));
                    }
                }
            }
        }
    }
    true
}

impl Site {
}

/// Does call `i` pass a function made in its caller whose body is small enough to be inlined into the copy of the array method
/// (`MAX_CALLEE`)? A guarded array-method copy (IPred::ProtoG) pays only then: with a large callback the copy keeps a
/// generic call per element, the out-of-line method does the same, and the copy only adds code (date-fns `format`,
/// valibot: 2-4% slower with every closure-taking site copied).
fn small_callback(i: &Inst, def: &FxHashMap<ValId, &Op>, fidx: &FxHashMap<DeclId, u32>, funcs: &[Func]) -> bool {
    let Op::CallMethod(_, _, args, _) = &i.op else { return false };
    let mut any = false;
    for a in args {
        if let Some(Op::MakeClosure(d, _) | Op::FuncObj(d)) = def.get(a) {
            match fidx.get(d) {
                Some(&t) if size(&funcs[t as usize]) <= arrcb_cb_max() => any = true,
                _ => return false,
            }
        }
    }
    any
}

/// Is the call `i` of `f` a guarded array-method site whose copy would pay (driver.rs cold_proto_g): a callback made at the
/// site, small enough to be inlined into the copy
pub fn arrcb_callback(f: &Func, i: &Inst, fidx: &FxHashMap<DeclId, u32>, funcs: &[Func]) -> bool {
    let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
    for j in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        def.insert(j.dst, &j.op);
    }
    small_callback(i, &def, fidx, funcs)
}

/// The largest callback a guarded array-method copy takes (`TSN_V2_ARRCB_CB`, default `ARRCB_CB`).
fn arrcb_cb_max() -> usize {
    static X: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *X.get_or_init(|| std::env::var("TSN_V2_ARRCB_CB").ok().and_then(|v| v.parse().ok()).unwrap_or(ARRCB_CB))
}
pub const ARRCB_CB: usize = MAX_CALLEE;

/// The call sites of `f` whose target is proven, in block / instruction order.
fn sites(f: &Func, p: Option<&predict::FuncPred>, fidx: &FxHashMap<DeclId, u32>, funcs: &[Func]) -> Vec<Site> {
    sites_ctr(f, p, None, fidx, funcs)
}

/// `sites`, where `ctr` is the predictions of f's contract body when f has a generic body too (`p` is then the generic
/// body's): a call the contract proves and the generic body does not is copied behind a guard (Guard::Ctr), or not at all
/// when there is no method load to guard
fn sites_ctr(f: &Func, p: Option<&predict::FuncPred>, ctr: Option<&predict::FuncPred>, fidx: &FxHashMap<DeclId, u32>, funcs: &[Func]) -> Vec<Site> {
    let generic = p;
    let p = ctr.or(p);
    let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
    for b in &f.blocks {
        for i in &b.insts {
            def.insert(i.dst, &i.op);
        }
    }
    let mut out = Vec::new();
    for b in &f.blocks {
        for i in &b.insts {
            let direct = |d: &DeclId| fidx.get(d).copied();
            let mut guard = None;
            let (t, fv) = match (&i.op, p.and_then(|p| p.insts.get(&i.dst))) {
                (Op::CallDirect(d, _), _) => (direct(d), None),
                (Op::Call(_, _, _), Some(IPred::Direct(d))) if ctr.is_some() && generic.and_then(|g| g.insts.get(&i.dst)) != Some(&IPred::Direct(*d)) => continue,
                (Op::Call(fv, _, _), Some(IPred::Direct(d))) => (direct(d), Some(*fv)),
                // the callee value is made here: its function is known without predictions
                (Op::Call(fv, _, _), _) => match def.get(fv) {
                    Some(Op::MakeClosure(d, _) | Op::FuncObj(d)) => (direct(d), Some(*fv)),
                    _ => continue,
                },
                (Op::CallMethod(..), Some(IPred::Direct(d))) => {
                    if ctr.is_some() && generic.and_then(|g| g.insts.get(&i.dst)) != Some(&IPred::Direct(*d)) {
                        guard = Some(Guard::Ctr(*d));
                    }
                    (direct(d), None)
                }
                // the lib method of a proven plain array: predict.rs only says Proto when the program cannot write
                // Array.prototype (predict_lib.rs may_write_array_proto) and no own / computed write of the key reaches
                // the receiver, so the loaded method is always the lib's: no run-time guard (TSN_V2_INLINE_GUARD=1 keeps
                // it, for checking that claim)
                (Op::CallMethod(_, k, _, _), Some(IPred::Proto(d, h))) => {
                    if keep_guard() {
                        guard = Some(Guard::Holder(*h, k.clone()));
                    }
                    (direct(d), None)
                }
                (Op::CallMethod(..), Some(IPred::ProtoG(d))) => {
                    guard = Some(Guard::Code(*d));
                    match direct(d).and_then(|t| lib_foreach(funcs, t)) {
                        Some(fe) if map_unused_on() && value_unused(f, i.dst) => {
                            guard = Some(Guard::MapUnused(*d));
                            (Some(fe), None)
                        }
                        _ => (direct(d), None),
                    }
                }
                (Op::CallMethod(..), Some(IPred::ProtoCha(d))) => {
                    guard = Some(Guard::Named(*d));
                    (direct(d), None)
                }
                (Op::CallMethod(..), Some(IPred::ProtoDirect(d))) if pd_max() > 0 => {
                    match direct(d) {
                        Some(t) if size(&funcs[t as usize]) <= pd_max() => {}
                        _ => continue,
                    }
                    guard = Some(Guard::Named(*d));
                    (direct(d), None)
                }
                _ => continue,
            };
            let Some(t) = t else { continue };
            if predict::contract::no_inline(p, i.dst) {
                continue;
            }
            let callee = &funcs[t as usize];
            let cells = if callee.ncaptures == 0 {
                None
            } else {
                // the closure's cells: only when the callee value is made here
                match fv.and_then(|v| def.get(&v)) {
                    Some(Op::MakeClosure(d, cs)) if *d == callee.id && cs.len() == callee.ncaptures as usize => Some(cs.clone()),
                    _ => continue,
                }
            };
            let site = Site { dst: i.dst, callee: t, cells, guard };
            // a guarded array method (ProtoG) pays for its copy only when the callback made here is inlined into it: the
            // generic map calling an unknown callback costs about what the copy would (pi .text +5% without this)
            if matches!(site.guard, Some(Guard::Code(_) | Guard::MapUnused(_))) && !small_callback(i, &def, fidx, funcs) {
                continue;
            }
            out.push(site);
        }
    }
    out
}

/// What inlining changed, for the incremental prediction after it (`predict::predict_again`): the functions that got
/// copies, and where each copied site-making instruction (`predict::makes_site`) came from.
pub struct Prov {
    /// per function: values below this number are the function's own (as predicted before inlining)
    old_len: Vec<u32>,
    /// (function, value of a copy) → (function, value) of the instruction in the program as predicted that it copies
    pub(super) map: FxHashMap<(u32, ValId), (u32, ValId)>,
    pub changed: Vec<bool>,
}

impl Prov {
    /// The instruction of the program as predicted that value `v` of function `fi` stands for (None: made by the inliner).
    pub fn origin(&self, fi: u32, v: ValId) -> Option<(u32, ValId)> {
        if v < self.old_len[fi as usize] { Some((fi, v)) } else { self.map.get(&(fi, v)).copied() }
    }
}

/// Inline proven small callees everywhere. Returns the new functions (same order and ids), what was inlined where
/// (one line per call site) and the provenance of the copies. `preds`: the predictions of the program as it was (their
/// `Direct` call targets).
pub fn inline_program(funcs: Vec<Func>, preds: &Predictions) -> (Vec<Func>, Vec<String>, Prov) {
    let n = funcs.len();
    let mut prov = Prov { old_len: funcs.iter().map(|f| f.tys.len() as u32).collect(), map: FxHashMap::default(), changed: vec![false; n] };
    let mut fidx = FxHashMap::default();
    for (i, f) in funcs.iter().enumerate() {
        fidx.insert(f.id, i as u32);
    }
    // the contract bodies of functions with a generic body too (predict_rcon.rs `generic_contracts`)
    let ctr: FxHashMap<DeclId, &predict::FuncPred> = preds.clones.iter().filter(|c| c.pred.contract.as_ref().is_some_and(|k| k.apply && k.on_fail == predict::contract::OnFail::Generic)).map(|c| (c.orig, &c.pred)).collect();
    let all_sites: Vec<Vec<Site>> = funcs.iter().map(|f| sites_ctr(f, preds.funcs.get(&f.id), ctr.get(&f.id).copied(), &fidx, &funcs)).collect();
    let edges: Vec<Vec<u32>> = all_sites.iter().map(|ss| ss.iter().map(|s| s.callee).collect()).collect();
    let order = predict::sccs(n, &edges);
    let mut scc_of = vec![0usize; n];
    for (k, c) in order.iter().enumerate() {
        for &f in c {
            scc_of[f as usize] = k;
        }
    }
    let stats = CallStats::new(&funcs, &fidx);
    let mut funcs = funcs;
    let cells = super::mir_cells::Stores::new(&funcs);
    let mut done: Vec<String> = Vec::new();
    for c in &order {
        for &fi in c {
            let fi = fi as usize;
            let f = &funcs[fi];
            if f.gk != GenKind::None || all_sites[fi].is_empty() {
                continue;
            }
            let mut g = f.clone();
            let mut todo: Vec<Site> = sites_ctr(&g, preds.funcs.get(&g.id), ctr.get(&g.id).copied(), &fidx, &funcs);
            let mut changed = false;
            for round in 0..ROUNDS {
                let mut any = false;
                for s in &todo {
                    let callee = &funcs[s.callee as usize];
                    if scc_of[s.callee as usize] == scc_of[fi] || !inlinable(callee, s, &g, &stats) || skipped(&callee.name) || keeps_clone(callee, preds) {
                        continue;
                    }
                    if size(&g) + size(callee) > MAX_CALLER {
                        break;
                    }
                    if inline_site(&mut g, s, callee, fi as u32, &mut prov) {
                        done.push(format!("{} into {}{}", if callee.name.is_empty() { "<anonymous>" } else { callee.name.as_str() }, g.name, if s.guard.is_some() { " (guarded)" } else { "" }));
                        any = true;
                    }
                }
                if !any {
                    break;
                }
                changed = true;
                // loop-carried copies of a callback (`callbackfn` read in the copied loop) become the value itself
                simplify_phis(&mut g);
                // the call sites the copies brought whose callee is made in this function (a callback of an inlined callee)
                let seen: Vec<ValId> = todo.iter().map(|s| s.dst).collect();
                todo = sites(&g, None, &fidx, &funcs).into_iter().filter(|s| !seen.contains(&s.dst) && !matches!(op_of(&g, s.dst), Some(Op::CallDirect(..)))).collect();
                let _ = round;
            }
            if !changed {
                continue;
            }
            post_inline_cleanup(&mut g, &cells);
            funcs[fi] = g;
            prov.changed[fi] = true;
        }
    }
    super::mir_yieldstar::run(&mut funcs, preds, &fidx, &cells, &mut prov, &mut done);
    (funcs, done, prov)
}

pub(super) fn post_inline_cleanup(g: &mut Func, cells: &super::mir_cells::Stores) {
    split_exc(g);
    simplify_phis(g);
    clear_unreachable(g);
    fold::known_functions(g);
    fold::coercible(g);
    clear_unreachable(g);
    fold::remove_dead_values(g);
    fold::single_store_cells(g);
    super::mir_cells::run(g, cells);
    fold::remove_dead_values(g);
}

/// A callee with a loop that the predictions gave an entry-checked clone (predict_pspec.rs: declared / int32 parameter
/// kinds): called, not copied, so that its loop runs in the clone (a copy is the generic body under the caller's facts,
/// which may know less: strbench's `(s) => seqCode(s, 300)`).
fn keeps_clone(callee: &Func, preds: &Predictions) -> bool {
    let Some(p) = preds.funcs.get(&callee.id) else { return false };
    // A mutating class method that works on typed arrays and delegates to other methods on `this` can
    // amortize one receiver check across the slot writes and nested calls. Copying its generic MIR
    // instead loses those fixed slots and each nested callee must check its own receiver again.
    if p.rcon.as_ref().is_some_and(|r| r.trusted && r.recv.iter().any(|v| !v.methods.is_empty() && v.writes.contains(&true)))
        && p.insts.values().any(|i| matches!(i, IPred::Ta(_) | IPred::TaI32(_) | IPred::TaW(_))) {
        return true;
    }
    p.hint.as_ref().is_some_and(|h| h.auto)
        && callee.blocks.iter().enumerate().any(|(bi, b)| mir::edges(b).iter().any(|x| (x.0 as usize) <= bi))
}

/// Debugging aid: `TSN_V2_INLINE_SKIP=a,b` never inlines the functions named a or b (to find the inlined call behind a
/// difference; `-inline` in TSN_V2_OPT turns inlining off as a whole).
pub(super) fn skipped(name: &str) -> bool {
    static SKIP: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    SKIP.get_or_init(|| std::env::var("TSN_V2_INLINE_SKIP").map(|v| v.split(',').map(str::to_string).filter(|x| !x.is_empty()).collect()).unwrap_or_default()).iter().any(|x| x == name)
}

fn op_of(f: &Func, v: ValId) -> Option<&Op> {
    f.blocks.iter().flat_map(|b| b.insts.iter()).find(|i| i.dst == v).map(|i| &i.op)
}

pub(super) fn new_val(f: &mut Func, t: MTy) -> ValId {
    f.tys.push(t);
    (f.tys.len() - 1) as ValId
}

pub(super) fn inst(dst: ValId, op: Op, src: u32) -> Inst {
    Inst { dst, op, hint: super::hir::HTy::Other, exc: Exc::None, src }
}

/// Replace the call defining `s.dst` in `f` (function `fi`) by a copy of `callee`. False when the call is not found
/// (already gone). The copies' site-making instructions are recorded in `prov`.
fn inline_site(f: &mut Func, s: &Site, callee: &Func, fi: u32, prov: &mut Prov) -> bool {
    let Some((bi, k)) = f.blocks.iter().enumerate().find_map(|(bi, b)| b.insts.iter().position(|i| i.dst == s.dst).map(|k| (bi, k))) else {
        return false;
    };
    // split: the call's block keeps what precedes the call, the continuation gets the rest and the terminator
    let blk = &mut f.blocks[bi];
    let rest: Vec<Inst> = blk.insts.drain(k + 1..).collect();
    let call = blk.insts.pop().unwrap();
    let term = std::mem::replace(&mut blk.term, Term::Unreachable);
    let cont = f.blocks.len() as BlockId;
    f.blocks.push(Block { params: vec![call.dst], insts: rest, term });
    let mut guard_to: Option<(ValId, BlockId)> = None;
    let (args, this): (Vec<ValId>, Option<ValId>) = match &call.op {
        Op::CallDirect(_, a) => (a.clone(), None),
        Op::Call(_, t, a) => (a.clone(), Some(*t)),
        Op::CallMethod(o, key, a, load) => {
            // the call loads the method first ([[Get]]: it may run a getter or throw like the call would)
            let m = match load {
                Some(m) => {
                    let l = f.blocks.iter_mut().flat_map(|b| b.insts.iter_mut()).find(|i| i.dst == *m).expect("the method call's load");
                    l.op = Op::GetProp(*o, key.clone());
                    *m
                }
                None => {
                    let m = new_val(f, MTy::V);
                    f.blocks[bi].insts.push(Inst { dst: m, op: Op::GetProp(*o, key.clone()), hint: call.hint.clone(), exc: call.exc.clone(), src: call.src });
                    m
                }
            };
            if let Some(gd) = &s.guard {
                // guessed target: run the copy only when the loaded method is that function, else call what was loaded
                let eq = new_val(f, MTy::Bool);
                match gd {
                    Guard::Holder(holder, k2) => {
                        let h = new_val(f, MTy::V);
                        f.blocks[bi].insts.push(inst(h, Op::LoadModVar(*holder), u32::MAX));
                        let expect = new_val(f, MTy::V);
                        f.blocks[bi].insts.push(Inst { dst: expect, op: Op::GetProp(h, k2.clone()), hint: super::hir::HTy::Other, exc: call.exc.clone(), src: u32::MAX });
                        f.blocks[bi].insts.push(inst(eq, Op::Bin(BinOp::StrictEq, m, expect), u32::MAX));
                    }
                    Guard::Code(d) | Guard::Ctr(d) | Guard::Named(d) => {
                        let t = new_val(f, MTy::V);
                        f.blocks[bi].insts.push(inst(t, Op::Native(format!("{FNIS}{:016x}", d.0), vec![m]), u32::MAX));
                        f.blocks[bi].insts.push(inst(eq, Op::Truthy(t), u32::MAX));
                    }
                    Guard::MapUnused(d) => {
                        let t = new_val(f, MTy::V);
                        f.blocks[bi].insts.push(inst(t, Op::Native(format!("{FNIS}{:016x}", d.0), vec![m, *o]), u32::MAX));
                        f.blocks[bi].insts.push(inst(eq, Op::Truthy(t), u32::MAX));
                    }
                }
                let r = new_val(f, MTy::V);
                let slow = f.blocks.len() as BlockId;
                f.blocks.push(Block { params: Vec::new(), insts: vec![Inst { dst: r, op: Op::Call(m, *o, a.clone()), hint: call.hint.clone(), exc: call.exc.clone(), src: call.src }], term: Term::Jump(cont, vec![r]) });
                // the fallback call is the original call (its result array, as `predict::makes_site` counts calls)
                if let Some(o) = prov.origin(fi, call.dst) {
                    prov.map.insert((fi, r), o);
                }
                guard_to = Some((eq, slow));
            }
            (a.clone(), Some(*o))
        }
        _ => unreachable!("inline_site: not a call"),
    };
    let mut undef: Option<ValId> = None;
    let mut get_undef = |f: &mut Func| -> ValId {
        *undef.get_or_insert_with(|| {
            let u = new_val(f, MTy::V);
            f.blocks[bi].insts.push(inst(u, Op::Const(Const::Undef), u32::MAX));
            u
        })
    };
    // callee value → caller value
    let mut map: Vec<ValId> = vec![ValId::MAX; callee.tys.len()];
    let base = f.blocks.len() as BlockId;
    // source locations: keep the callee's offsets unless the caller names another location at the same offset
    let mut off_map: FxHashMap<u32, u32> = FxHashMap::default();
    let mut next_off = f.locs.iter().map(|l| l.off).chain(callee.locs.iter().map(|l| l.off)).max().map_or(0, |m| m + 1);
    // Error.stack: every location of the copy also names its JS frames (the callee's, then the call site's chain)
    let frame = |g: &Func, l: &mir::Loc| mir::InlFrame {
        id: g.id.0,
        name: if g.is_init { String::new() } else { g.name.clone() },
        kind: mir::sym_kind(&g.kind),
        url: l.url.clone(),
        line: l.line,
        col: l.col,
    };
    let site_chain: Vec<mir::InlFrame> = match f.locs.iter().find(|x| x.off == call.src) {
        Some(cl) if !cl.inl.is_empty() => cl.inl.clone(),
        Some(cl) => vec![frame(f, cl)],
        None => vec![mir::InlFrame { id: f.id.0, name: if f.is_init { String::new() } else { f.name.clone() }, kind: mir::sym_kind(&f.kind), url: String::new(), line: 0, col: 0 }],
    };
    let callee_locs: Vec<mir::Loc> = callee
        .locs
        .iter()
        .map(|l| {
            let mut l2 = l.clone();
            let mut ch = if l.inl.is_empty() { vec![frame(callee, l)] } else { l.inl.clone() };
            ch.extend(site_chain.iter().cloned());
            l2.inl = ch;
            l2
        })
        .collect();
    for l in &callee_locs {
        match f.locs.iter().find(|x| x.off == l.off) {
            Some(x) if x == l => {}
            Some(_) => {
                let mut l2 = l.clone();
                l2.off = next_off;
                next_off += 1;
                off_map.insert(l.off, l2.off);
                f.locs.push(l2);
            }
            None => f.locs.push(l.clone()),
        }
    }
    f.locs.sort_by_key(|l| l.off);
    let off = |o: u32| -> u32 { off_map.get(&o).copied().unwrap_or(o) };
    // first pass: the values standing for the callee's parameters / this / environment, and fresh values for the rest
    for b in &callee.blocks {
        for &p in &b.params {
            map[p as usize] = new_val(f, callee.tys[p as usize]);
        }
        for i in &b.insts {
            map[i.dst as usize] = match &i.op {
                // a rest parameter: an array of the remaining arguments
                Op::Param(n) if callee.rest && *n + 1 == callee.nparams => {
                    let r = new_val(f, MTy::V);
                    let xs = args.get(*n as usize..).map(|x| x.to_vec()).unwrap_or_default();
                    f.blocks[bi].insts.push(inst(r, Op::NewArr(xs), u32::MAX));
                    r
                }
                Op::Param(n) => match args.get(*n as usize) {
                    Some(&a) => a,
                    None => get_undef(f),
                },
                Op::This => match this {
                    Some(t) => t,
                    None => get_undef(f),
                },
                Op::NewTarget => get_undef(f),
                Op::EnvCell(n) | Op::EnvVal(n) => match &s.cells {
                    Some(cs) => cs[*n as usize],
                    None => unreachable!("inline: EnvCell of a callee without captures"),
                },
                _ => new_val(f, callee.tys[i.dst as usize]),
            };
        }
    }
    let mv = |v: ValId| map[v as usize];
    let mvs = |vs: &[ValId]| vs.iter().map(|&v| map[v as usize]).collect::<Vec<_>>();
    let mexc = |e: &Exc| match e {
        Exc::None => Exc::None,
        Exc::Ret => call.exc.clone(),
        Exc::To(h, a) => Exc::To(h + base, mvs(a)),
    };
    for b in &callee.blocks {
        let params = b.params.iter().map(|&p| mv(p)).collect();
        let mut insts = Vec::with_capacity(b.insts.len());
        for i in &b.insts {
            if matches!(i.op, Op::Param(_) | Op::This | Op::NewTarget | Op::EnvCell(_) | Op::EnvVal(_)) {
                continue;
            }
            // a callee without locations (a built-in written in TS, mir_exc::Ctx): its errors name the call, as when called
            let src = if i.src != u32::MAX {
                off(i.src)
            } else if callee.locs.is_empty() && !matches!(i.exc, Exc::None) {
                call.src
            } else {
                u32::MAX
            };
            insts.push(Inst { dst: mv(i.dst), op: map_op(&i.op, &mv), hint: i.hint.clone(), exc: mexc(&i.exc), src });
        }
        let term = match &b.term {
            Term::Jump(t, a) => Term::Jump(t + base, mvs(a)),
            Term::Branch(c, t, ta, e, ea) => Term::Branch(mv(*c), t + base, mvs(ta), e + base, mvs(ea)),
            Term::Return(v) => Term::Jump(cont, vec![mv(*v)]),
            Term::Unreachable => Term::Unreachable,
            Term::Throw(v, e, o) => Term::Throw(mv(*v), mexc(e), if *o == u32::MAX { *o } else { off(*o) }),
            Term::Yield { .. } | Term::Await { .. } => unreachable!("inline: suspension in an inlined callee"),
        };
        f.blocks.push(Block { params, insts, term });
    }
    let ci = s.callee;
    for i in callee.blocks.iter().flat_map(|b| b.insts.iter()) {
        if predict::makes_site(&i.op)
            && let Some(o) = prov.origin(ci, i.dst)
        {
            prov.map.insert((fi, map[i.dst as usize]), o);
        }
    }
    f.blocks[bi].term = match guard_to {
        Some((eq, slow)) => Term::Branch(eq, base, Vec::new(), slow, Vec::new()),
        None => Term::Jump(base, Vec::new()),
    };
    true
}

/// The operation with its operands renamed.
pub(super) fn map_op(op: &Op, m: &dyn Fn(ValId) -> ValId) -> Op {
    let ms = |vs: &[ValId]| vs.iter().map(|&v| m(v)).collect::<Vec<_>>();
    match op {
        Op::Const(c) => Op::Const(c.clone()),
        Op::Param(n) => Op::Param(*n),
        Op::Unary(u, x) => Op::Unary(*u, m(*x)),
        Op::Bin(b, x, y) => Op::Bin(*b, m(*x), m(*y)),
        Op::Truthy(x) => Op::Truthy(m(*x)),
        Op::ToNum(x) => Op::ToNum(m(*x)),
        Op::ToStr(x) => Op::ToStr(m(*x)),
        Op::TypeChk(x, c) => Op::TypeChk(m(*x), c.clone()),
        Op::IsNullish(x) => Op::IsNullish(m(*x)),
        Op::LoadModVar(d) => Op::LoadModVar(*d),
        Op::StoreModVar(d, x) => Op::StoreModVar(*d, m(*x)),
        Op::CallDirect(d, xs) => Op::CallDirect(*d, ms(xs)),
        Op::EvalMods(steps) => Op::EvalMods(steps.clone()),
        Op::Builtin(b, xs) => Op::Builtin(b.clone(), ms(xs)),
        Op::Native(n, xs) => Op::Native(n.clone(), ms(xs)),
        Op::NewObj(ks, xs) => Op::NewObj(ks.clone(), ms(xs)),
        Op::GetProp(o, k) => Op::GetProp(m(*o), k.clone()),
        Op::GetElem(o, k) => Op::GetElem(m(*o), m(*k)),
        Op::SetProp(o, k, v) => Op::SetProp(m(*o), k.clone(), m(*v)),
        Op::SetElem(o, k, v) => Op::SetElem(m(*o), m(*k), m(*v)),
        Op::NewCell(x) => Op::NewCell(m(*x)),
        Op::LoadCell(x) => Op::LoadCell(m(*x)),
        Op::StoreCell(c, x) => Op::StoreCell(m(*c), m(*x)),
        Op::EnvCell(n) => Op::EnvCell(*n),
        Op::EnvVal(n) => Op::EnvVal(*n),
        Op::MakeClosure(d, xs) => Op::MakeClosure(*d, ms(xs)),
        Op::FuncObj(d) => Op::FuncObj(*d),
        Op::Call(fv, t, xs) => Op::Call(m(*fv), m(*t), ms(xs)),
        Op::Construct(fv, xs, nt, s) => Op::Construct(m(*fv), ms(xs), m(*nt), s.clone()),
        Op::NewTarget => Op::NewTarget,
        Op::CallMethod(o, k, xs, l) => Op::CallMethod(m(*o), k.clone(), ms(xs), l.map(m)),
        Op::CallMethodElem(o, k, xs, l) => Op::CallMethodElem(m(*o), m(*k), ms(xs), l.map(m)),
        Op::LoadMethod(o, k) => Op::LoadMethod(m(*o), k.clone()),
        Op::LoadMethodElem(o, k) => Op::LoadMethodElem(m(*o), m(*k)),
        Op::NewArr(xs) => Op::NewArr(ms(xs)),
        Op::This => Op::This,
        Op::Global(s) => Op::Global(s.clone()),
        Op::RegExpLit(a, b) => Op::RegExpLit(a.clone(), b.clone()),
        Op::Class(c, xs) => Op::Class(c.clone(), ms(xs)),
        Op::Prim(p, xs) => Op::Prim(p.clone(), ms(xs)),
        Op::CatchValue => Op::CatchValue,
        Op::ResumeKind => Op::ResumeKind,
        Op::ResumeVal => Op::ResumeVal,
        Op::DelegateIter(x) => Op::DelegateIter(m(*x)),
        Op::DelegateStep(a, b, c) => Op::DelegateStep(m(*a), m(*b), m(*c)),
    }
}

/// End a block after every instruction with an edge to a handler that is not its last (MIR builder's shape: the handler
/// receives the values as they were before the instruction, and nothing after it in the block has run).
pub(super) fn split_exc(f: &mut Func) {
    let mut bi = 0;
    while bi < f.blocks.len() {
        let pos = f.blocks[bi].insts.iter().position(|i| matches!(i.exc, Exc::To(..)));
        if let Some(k) = pos
            && k + 1 < f.blocks[bi].insts.len()
        {
            let rest: Vec<Inst> = f.blocks[bi].insts.drain(k + 1..).collect();
            let term = std::mem::replace(&mut f.blocks[bi].term, Term::Unreachable);
            let nb = f.blocks.len() as BlockId;
            f.blocks.push(Block { params: Vec::new(), insts: rest, term });
            f.blocks[bi].term = Term::Jump(nb, Vec::new());
        }
        bi += 1;
    }
}

/// Remove trivial block parameters (every edge passes the same value, or parameters that are that value): uses read the
/// value. The SSA builder keeps them (a variable read after a merge or in a loop), which hides that the value is one object
/// (inlining) or does not change in a loop (emit_c_fast.rs hoists what it reads of it).
/// Copy propagation over block parameters: a parameter is first unknown, then the one value all its edges pass, then (two
/// different values) itself.
pub fn simplify_phis(f: &mut Func) {
    simplify_phis_of(f, false)
}

/// `simplify_phis` of the parameters that hold a cell only (generators and async functions, whose other trivial parameters
/// stay): a cell passed along edges is the one cell, so mir_capval.rs / mir_cells.rs see all its uses.
pub fn simplify_cell_phis(f: &mut Func) {
    simplify_phis_of(f, true)
}

fn simplify_phis_of(f: &mut Func, cells_only: bool) {
    const UNKNOWN: ValId = ValId::MAX;
    // root[v]: what v is — itself for everything but a parameter found trivial
    let mut root: Vec<ValId> = (0..f.tys.len() as ValId).collect();
    let mut inc: Vec<(ValId, Vec<ValId>)> = Vec::new();
    let mut at: FxHashMap<ValId, usize> = FxHashMap::default();
    for b in &f.blocks {
        for &p in &b.params {
            at.insert(p, inc.len());
            inc.push((p, Vec::new()));
        }
    }
    if inc.is_empty() {
        return;
    }
    for b in &f.blocks {
        for (t, args) in mir::edges(b) {
            for (&p, &a) in f.blocks[t as usize].params.iter().zip(args) {
                inc[at[&p]].1.push(a);
            }
        }
    }
    // the parameters each parameter is passed to
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); inc.len()];
    let mut work: Vec<usize> = Vec::new();
    for (k, (p, args)) in inc.iter().enumerate() {
        if !args.is_empty() {
            root[*p as usize] = UNKNOWN;
            work.push(k);
        }
        for a in args {
            if let Some(&x) = at.get(a) {
                users[x].push(k);
            }
        }
    }
    work.reverse();
    while let Some(k) = work.pop() {
        let (p, args) = &inc[k];
        let old = root[*p as usize];
        if old == *p {
            continue;
        }
        let mut one = UNKNOWN;
        for a in args {
            let r = root[*a as usize];
            if r == UNKNOWN || r == one {
                continue;
            }
            one = if one == UNKNOWN { r } else { *p };
            if one == *p {
                break;
            }
        }
        if one != old {
            root[*p as usize] = one;
            work.extend(users[k].iter().copied());
        }
    }
    let gone: FxHashMap<ValId, ValId> = inc
        .iter()
        .filter(|(p, _)| root[*p as usize] != *p && root[*p as usize] != UNKNOWN && (!cells_only || f.tys[*p as usize] == mir::MTy::Cell))
        .map(|(p, _)| (*p, root[*p as usize]))
        .collect();
    if gone.is_empty() {
        return;
    }
    let keep: Vec<Vec<bool>> = f.blocks.iter().map(|b| b.params.iter().map(|p| !gone.contains_key(p)).collect()).collect();
    for b in f.blocks.iter_mut() {
        for_each_edge_args(b, &mut |t, args| {
            let k = &keep[t as usize];
            let mut n = 0;
            args.retain(|_| {
                n += 1;
                k.get(n - 1).copied().unwrap_or(true)
            });
        });
    }
    for (b, k) in f.blocks.iter_mut().zip(&keep) {
        let mut n = 0;
        b.params.retain(|_| {
            n += 1;
            k[n - 1]
        });
    }
    replace_uses(f, &gone);
}

/// Replace every use of a value by its entry in `repl` (followed transitively).
pub fn replace_uses(f: &mut Func, repl: &FxHashMap<ValId, ValId>) {
    if repl.is_empty() {
        return;
    }
    fn find(r: &FxHashMap<ValId, ValId>, mut v: ValId) -> ValId {
        while let Some(&x) = r.get(&v) {
            v = x;
        }
        v
    }
    let r = |v: ValId| find(repl, v);
    for b in f.blocks.iter_mut() {
        for i in b.insts.iter_mut() {
            i.op = map_op(&i.op, &r);
            if let Exc::To(_, a) = &mut i.exc {
                a.iter_mut().for_each(|x| *x = r(*x));
            }
        }
        b.term = match &b.term {
            Term::Jump(t, a) => Term::Jump(*t, a.iter().map(|&x| r(x)).collect()),
            Term::Branch(c, t, ta, e, ea) => Term::Branch(r(*c), *t, ta.iter().map(|&x| r(x)).collect(), *e, ea.iter().map(|&x| r(x)).collect()),
            Term::Return(v) => Term::Return(r(*v)),
            Term::Throw(v, e, o) => Term::Throw(
                r(*v),
                match e {
                    Exc::To(h, a) => Exc::To(*h, a.iter().map(|&x| r(x)).collect()),
                    e => e.clone(),
                },
                *o,
            ),
            Term::Yield { val, resume } => Term::Yield { val: r(*val), resume: *resume },
            Term::Await { val, resume } => Term::Await { val: r(*val), resume: *resume },
            Term::Unreachable => Term::Unreachable,
        };
    }
}

pub(super) fn reachable_blocks(f: &Func) -> Vec<bool> {
    let mut seen = vec![false; f.blocks.len()];
    let mut stack = vec![0 as BlockId];
    seen[0] = true;
    while let Some(b) = stack.pop() {
        for (t, _) in mir::edges(&f.blocks[b as usize]) {
            if !seen[t as usize] {
                seen[t as usize] = true;
                stack.push(t);
            }
        }
    }
    seen
}

/// Empty the blocks no path from the entry reaches (the continuation of a callee that always throws, and what only it
/// reaches): their values may name parameters of blocks without predecessors, which nothing defines.
pub(super) fn clear_unreachable(f: &mut Func) {
    let seen = reachable_blocks(f);
    for (b, s) in f.blocks.iter_mut().zip(seen) {
        if !s {
            *b = Block { params: Vec::new(), insts: Vec::new(), term: Term::Unreachable };
        }
    }
}

/// Visit the argument lists of every edge out of `b` (terminator and exception edges) mutably.
pub fn for_each_edge_args(b: &mut Block, g: &mut dyn FnMut(BlockId, &mut Vec<ValId>)) {
    match &mut b.term {
        Term::Jump(t, a) => g(*t, a),
        Term::Branch(_, t, ta, e, ea) => {
            g(*t, ta);
            g(*e, ea);
        }
        Term::Throw(_, Exc::To(h, a), _) => g(*h, a),
        _ => {}
    }
    for i in b.insts.iter_mut() {
        if let Exc::To(h, a) = &mut i.exc {
            g(*h, a);
        }
    }
}
