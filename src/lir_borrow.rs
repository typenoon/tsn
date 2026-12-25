//! Frame storage for dense arrays borrowed by synchronous readers.
//!
//! The summary is a precondition on one parameter. Every reference read in the
//! lowered function must be accounted for. The caller must pass a fresh dense
//! array satisfying the length bound. No forwarding through aliases, block
//! parameters, handlers, suspensions, stores, or generic call entries.
//! Dataflow is for reusing storage *after* that proof, never a proof of
//! non-escape by itself.
use crate::emit_c::{live_in, operands, succs};
use crate::hir::{FnKind, GenKind, Module};
use crate::lir::{LExc, LFunc, LOp, LTy, LVal, Strings};
use crate::lir_opt::OOp;
use crate::mir::{Func, Op};
use crate::mir_temps::Kind;
use crate::predict::{FuncPred, IPred, Predictions};
use rustc_hash::{FxHashMap, FxHashSet};
use super::getter::{counts, plain};

const MAX_LEN: usize = 8;

// A missing index may invoke an inherited getter with the array as
// receiver. Only exact, nonnegative, present indices can be certified.
fn index(def: &[Option<&LOp>], mut k: LVal) -> Option<usize> {
    for _ in 0..5 {
        match *def[k as usize]? {
            LOp::ConstF64(v) if v >= 0. && v < MAX_LEN as f64 && v.fract() == 0. => return Some(v as usize),
            LOp::Opt(OOp::ConstI32(v)) if (0..MAX_LEN as i32).contains(&v) => return Some(v as usize),
            LOp::BoxF64(x) | LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64 | LTy::F64,
                LTy::I32 | LTy::I64 | LTy::F64 | LTy::V, x)) => k = x,
            _ => break,
        }
    }
    None
}

fn summary(f: &LFunc, strs: &Strings) -> Vec<(usize, usize)> {
    let uses = counts(f);
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    let mut def = vec![None; f.tys.len()];
    let mut params = vec![0; f.ptys.len()];
    for i in insts() {
        def[i.dst as usize] = Some(&i.op);
        if let LOp::Param(n) = i.op {
            let Some(count) = params.get_mut(n as usize) else { return vec![] };
            *count += 1;
        }
    }
    let mut out = vec![];
    for i in insts() {
        let LOp::Param(n) = i.op else { continue };
        let (n, v) = (n as usize, i.dst);
        if f.ptys[n] != LTy::V || params[n] != 1 || uses[v as usize] == 0 { continue; }
        let (mut accounted, mut need) = (0, 0);
        for j in insts() {
            match &j.op {
                LOp::Opt(OOp::ArrLen(o)) if *o == v => {}
                LOp::GetIC(_, o, k) | LOp::Opt(OOp::GetM(_, o, k))
                    if *o == v && strs.list[*k as usize] == "length" => {}
                LOp::GetElemV(o, k) | LOp::Opt(OOp::ArrGet(o, k, _) | OOp::ArrGetD(o, k, _)
                    | OOp::ArrGetV(o, k, _) | OOp::ArrGetDN(o, k, _) | OOp::ArrGetIN(o, k, _))
                    if *o == v => {
                    let Some(ix) = index(&def, *k) else { continue };
                    need = need.max(ix + 1);
                }
                // rt/tsn2_bytes.h reads the source length and only present
                // elements. Coercion sees the element, never the container.
                LOp::Native(name, args) if name == "__tsn2_ta_set" && args.len() == 3 && args[1] == v => {}
                _ => continue,
            }
            accounted += 1;
        }
        if uses[v as usize] == accounted { out.push((n, need)); }
    }
    out
}

/// Demand-driven: lower each requested reader once, regardless of how many
/// literals call it. Fingerprint only the facts relevant to each caller.
pub(super) fn plan(fs: &[Func], ps: &mut Predictions, nothrow: &super::Nothrow) {
    let start = std::time::Instant::now();
    let mut requests = Vec::new();
    let mut targets = FxHashSet::default();
    let mut dynamic = FxHashSet::default();
    for f in fs {
        let Some(p) = ps.funcs.get(&f.id) else { continue };
        if !plain(f, p) || !p.stack.is_empty() { continue; }
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let arrays: FxHashSet<_> = insts().filter(|i| matches!(&i.op, Op::NewArr(xs)
            if (1..=MAX_LEN).contains(&xs.len()))).map(|i| i.dst).collect();
        if arrays.is_empty() { continue; }
        for i in insts() {
            let (d, args) = match (&i.op, p.insts.get(&i.dst)) {
                (Op::CallDirect(d, args), _) | (Op::Call(_, _, args) | Op::CallMethod(_, _, args, _),
                    Some(IPred::Direct(d))) => (*d, args),
                (Op::CallMethod(_, k, args, _), Some(IPred::ProtoIC))
                    if k == "set" && args.len() == 2 && arrays.contains(&args[0]) => {
                    dynamic.insert(f.id);
                    continue;
                }
                _ => continue,
            };
            for (n, a) in args.iter().enumerate() {
                if arrays.contains(a) {
                    targets.insert(d);
                    requests.push((f.id, d, n));
                }
            }
        }
    }
    let mut summaries = FxHashMap::default();
    let mut method = None;
    let mut analyzed = 0;
    for f in fs {
        let candidate = !dynamic.is_empty() && f.kind == FnKind::Method && f.name == "set" && f.nparams == 2
            && f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(&i.op, Op::Native(k, _) if k == "__tsn2_ta_set"));
        if (!targets.contains(&f.id) && !candidate) || f.rest || f.nparams == 0 { continue; }
        let Some(p) = ps.funcs.get(&f.id) else { continue };
        if !plain(f, p) || !matches!(f.kind, FnKind::Normal | FnKind::Arrow | FnKind::Method) { continue; }
        let (l, strs) = super::lower_fn(f, p, nothrow, 0);
        analyzed += 1;
        for (n, need) in summary(&l, &strs) {
            if candidate && n == 0 && need == 0 { method = Some(f.id); }
            summaries.insert((f.id, n), need);
        }
    }
    let mut accepted = 0;
    for &(caller, d, n) in &requests {
        if let Some(&need) = summaries.get(&(d, n)) {
            ps.funcs.get_mut(&caller).unwrap().borrows.insert((d, n), need);
            accepted += 1;
        }
    }
    for id in &dynamic { ps.funcs.get_mut(id).unwrap().borrow_set = method; }
    if std::env::var_os("TSN_V2_STATS").is_some() {
        eprintln!("v2 borrow: {} requests, {analyzed} reader bodies, {accepted} direct facts, {} guard candidates, {} us",
            requests.len(), if method.is_some() { dynamic.len() } else { 0 }, start.elapsed().as_micros());
    }
}

pub(super) fn run(f: &mut LFunc, strs: &Strings, p: &FuncPred) {
    if p.borrows.is_empty() && p.borrow_set.is_none() { return; }
    let mut candidates = Vec::new();
    let mut lengths = vec![0; f.tys.len()];
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let LOp::NewArr(xs) = &i.op && (1..=MAX_LEN).contains(&xs.len()) && matches!(i.exc, LExc::None) {
            candidates.push(i.dst);
            lengths[i.dst as usize] = xs.len();
        }
    }
    if candidates.is_empty() { return; }
    let uses = counts(f);
    let mut ok = vec![0; uses.len()];
    let mut guards = FxHashMap::default();
    for (bi, b) in f.blocks.iter().enumerate() {
        for i in &b.insts {
            match &i.op {
                LOp::Opt(OOp::Call { d, args, .. }) => {
                    for (n, &arg) in args.iter().enumerate() {
                        let j = arg as usize;
                        if lengths[j] != 0 && p.borrows.get(&(*d, n)).is_some_and(|&bound| lengths[j] >= bound) {
                            ok[j] += 1;
                        }
                    }
                }
                LOp::Opt(OOp::CallM(_, _, k, args)) if p.borrow_set.is_some() && strs.list[*k as usize] == "set"
                    && args.len() == 2 && lengths[args[0] as usize] != 0 && uses[args[0] as usize] == 1 => {
                    guards.insert(args[0], bi);
                    ok[args[0] as usize] += 1;
                }
                _ => {}
            }
        }
    }
    candidates.retain(|&x| ok[x as usize] > 0 && ok[x as usize] == uses[x as usize]);
    if candidates.is_empty() { return; }
    let live = live_in(f);
    let out = |bi: usize| -> FxHashSet<_> {
        succs(&f.blocks[bi]).into_iter().flat_map(|(t, _)| live[t as usize].iter().copied()).collect()
    };
    // A single syntactic call may run repeatedly. Each dynamic miss must see
    // the *same* identity until the next definition. Decline if live out.
    candidates.retain(|x| guards.get(x).is_none_or(|&b| !out(b).contains(x)));
    if candidates.is_empty() { return; }
    // Record interference at each allocation, walking backwards over all
    // normal and exceptional successors. Cap analysis and extra frame size.
    candidates.truncate(16);
    let mut conflicts = FxHashSet::default();
    for (bi, b) in f.blocks.iter().enumerate() {
        let mut now = out(bi);
        for i in b.insts.iter().rev() {
            now.remove(&i.dst);
            if candidates.contains(&i.dst) {
                for &v in &candidates {
                    if now.contains(&v) {
                        conflicts.insert((i.dst, v));
                        conflicts.insert((v, i.dst));
                    }
                }
            }
            now.extend(operands(f, &i.op));
        }
    }
    let mut slots = Vec::new();
    let mut assigned = FxHashMap::default();
    for v in candidates {
        let free = slots.iter().find(|s| !assigned.iter().any(|(&u, id)| id == *s && conflicts.contains(&(u, v))));
        let slot = if let Some(&s) = free { s } else if slots.len() < 2 { slots.push(v); v } else { continue };
        assigned.insert(v, slot);
    }
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        if let LOp::NewArr(xs) = &i.op && let Some(&slot) = assigned.get(&i.dst) {
            i.op = LOp::Opt(OOp::NewArrStk(xs.clone(), slot, crate::mir_escape::arr_cap(xs.len())));
        } else if let LOp::Opt(OOp::CallM(n, o, k, args)) = &i.op
            && let Some(d) = p.borrow_set && let &[a, offset] = args.as_slice()
            && guards.contains_key(&a) && assigned.contains_key(&a)
        {
            i.op = LOp::Opt(OOp::BorrowSet(*n, *o, *k, d, a, offset));
        }
    }
}

pub(super) fn kind(f: &LFunc, v: LVal) -> Kind {
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        match &i.op {
            LOp::Opt(OOp::BorrowSet(_, _, _, _, a, _)) if *a == v => return Kind::GuardedArray,
            LOp::Opt(OOp::Call { args, .. }) if args.contains(&v) => return Kind::BorrowArray,
            _ => {}
        }
    }
    Kind::IterArray
}

// Check the unspecialized body before reachability, inlining or cloning.
// An annotation requests a diagnostic. In particular it is never imported
// into the caller's cache as a proof or a trusted native contract.
pub(super) fn check_annotations(mods: &[Module], fs: &[Func]) {
    if !mods.iter().any(|m| m.decls.iter().any(|d| !d.borrow_checks.is_empty())) { return; }
    let by_id: FxHashMap<_, _> = fs.iter().map(|f| (f.id, f)).collect();
    for m in mods {
        for d in m.decls.iter().filter(|d| !d.borrow_checks.is_empty()) {
            let facts = by_id.get(&d.id).filter(|f| !f.rest && f.gk == GenKind::None
                && matches!(f.kind, FnKind::Normal | FnKind::Arrow | FnKind::Method)
                && f.nparams as usize == d.params.len()).map(|f| {
                let mut strs = Strings::default();
                let l = crate::lir::specialize(f, &mut strs, &FuncPred::none(f), &Default::default());
                summary(&l, &strs)
            }).unwrap_or_default();
            for name in &d.borrow_checks {
                let pos = format!("{}:{} {} @tsnBorrow {name}", m.path, d.line, d.path);
                let mut ns = d.params.iter().enumerate().filter(|(_, s)| *s == name);
                let Some((n, _)) = ns.next().filter(|_| name != "_" && ns.next().is_none()) else {
                    eprintln!("warning: {pos}: expected a single named parameter");
                    continue;
                };
                match facts.iter().find(|(i, _)| *i == n) {
                    None => eprintln!("warning: {pos}: cannot prove synchronous, non-retaining dense array reads"),
                    Some((_, min)) if std::env::var_os("TSN_V2_STATS").is_some() =>
                        eprintln!("v2 borrow: {pos}: verified for fresh dense arrays with length >= {min}"),
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::DeclId;
    use crate::lir::{LBlock, LInst, LTerm};

    fn inst(dst: LVal, op: LOp) -> LInst {
        LInst { dst, op, exc: LExc::None, src: 0 }
    }

    fn function(insts: Vec<LInst>) -> LFunc {
        LFunc {
            nsites: 1, ncaptures: 0, id: DeclId(4), name: String::new(), nparams: 1, tys: vec![LTy::V; 9],
            is_init: false, once: false, loop_callee: false, kind: FnKind::Normal, rest: false, rest_local: false,
            inst_hint: 0, length: 1, ptys: vec![LTy::V], rty: LTy::V, locals: vec![], shapes: vec![], mods: vec![],
            hint: None, rcon: None, gk: GenKind::None, locs: vec![],
            blocks: vec![LBlock { params: vec![], insts, term: LTerm::Return(3) }],
        }
    }

    fn pred() -> FuncPred {
        let mut p = FuncPred::none(&Func {
            id: DeclId(4), name: String::new(), nparams: 1, blocks: vec![], tys: vec![],
            is_init: false, kind: FnKind::Normal, rest: false, inst_hint: 0, length: 1,
            ncaptures: 0, gk: GenKind::None, locs: vec![],
        });
        p.borrows.insert((DeclId(9), 0), 1);
        p.borrow_set = Some(DeclId(7));
        p
    }

    #[test]
    fn only_bounded_reads_of_the_unique_parameter() {
        let mut f = function(vec![inst(0, LOp::Param(0)), inst(1, LOp::ConstF64(2.)),
            inst(2, LOp::BoxF64(1)), inst(3, LOp::GetElemV(0, 2))]);
        f.tys[1] = LTy::F64;
        let s = Strings::default();
        assert_eq!(summary(&f, &s), [(0, 3)]);
        for k in [-1., 1.25, 8., f64::NAN] {
            f.blocks[0].insts[1].op = LOp::ConstF64(k);
            assert!(summary(&f, &s).is_empty());
        }
        f.blocks[0].insts[1].op = LOp::ConstF64(2.);
        f.blocks[0].term = LTerm::Return(0);
        assert!(summary(&f, &s).is_empty());
        f.blocks[0].term = LTerm::Return(3);
        f.blocks[0].insts[3].exc = LExc::To(0, vec![0]);
        assert!(summary(&f, &s).is_empty());
        f.blocks[0].insts[3].exc = LExc::None;
        for extra in [LOp::Param(0), LOp::NewCell(0), LOp::Native("__tsn2_ta_set".into(), vec![0,0,2])] {
            f.blocks[0].insts.push(inst(4, extra));
            assert!(summary(&f, &s).is_empty());
            f.blocks[0].insts.pop();
        }
    }

    fn call(a: LVal) -> LOp {
        LOp::Opt(OOp::Call { d: DeclId(9), env: None, this: None, args: vec![a] })
    }

    #[test]
    fn reuse_only_after_last_reader_including_exceptional_paths() {
        let mut f = function(vec![inst(0, LOp::Param(0)), inst(1, LOp::NewArr(vec![0])),
            inst(2, LOp::NewArr(vec![0])), inst(3, call(2)), inst(4, call(1)),
            inst(5, LOp::NewArr(vec![0])), inst(6, call(5))]);
        let mut exceptional = f.clone();
        let slots = |f: &LFunc| f.blocks[0].insts.iter().filter_map(|i| match i.op {
            LOp::Opt(OOp::NewArrStk(_, slot, _)) => Some(slot), _ => None,
        }).collect::<Vec<_>>();
        run(&mut f, &Strings::default(), &pred());
        assert_eq!(slots(&f), [1, 2, 1]);
        exceptional.blocks[0].insts[6].exc = LExc::To(1, vec![]);
        exceptional.blocks.push(LBlock { params: vec![], insts: vec![inst(7, call(1))], term: LTerm::Return(7) });
        run(&mut exceptional, &Strings::default(), &pred());
        assert_eq!(slots(&exceptional), [1, 2, 2]);
    }

    #[test]
    fn one_method_call_in_a_loop_is_not_a_single_use() {
        let mut s = Strings::default();
        let key = s.intern("set");
        let mut f = function(vec![inst(0, LOp::Param(0)), inst(1, LOp::NewArr(vec![0]))]);
        f.blocks[0].term = LTerm::Jump(1, vec![]);
        f.blocks.push(LBlock { params: vec![], insts: vec![
            inst(3, LOp::Opt(OOp::CallM(0, 0, key, vec![1,0])))], term: LTerm::Jump(1, vec![]) });
        run(&mut f, &s, &pred());
        assert!(matches!(f.blocks[0].insts[1].op, LOp::NewArr(_)));
        f.blocks[1].term = LTerm::Jump(0, vec![]);
        run(&mut f, &s, &pred());
        assert!(matches!(f.blocks[1].insts[0].op, LOp::Opt(OOp::BorrowSet(..))));
    }
}
