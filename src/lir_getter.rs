//! A getter passed straight to a synchronous direct callee, e.g.
//! `consume(() => buffer)`. Keep the actual capture and the ordinary call at
//! its original position. Only the otherwise unobservable wrapper is local.
//!
//! The proof has two parts. In the consumer, the parameter can only supply
//! the environment of the direct getter call. In the producer, a fresh getter
//! can only go into that exact parameter of that exact direct entry. In both
//! checks every read counts, including exception edges, and no phi, guard,
//! alternate entry or suspension can keep a reference to the wrapper.
use crate::hir::{DeclId, FnKind, GenKind};
use crate::lir::{LExc, LFunc, LOp, LTy};
use crate::lir_opt::OOp;
use crate::mir::{Func, Op, Term};
use crate::predict::{FuncPred, IPred, Predictions};
use rustc_hash::{FxHashMap, FxHashSet};

fn getter(f: &Func) -> bool {
    let [b] = f.blocks.as_slice() else { return false };
    let [i] = b.insts.as_slice() else { return false };
    f.kind == FnKind::Arrow && f.gk == GenKind::None && f.nparams == 0 && f.ncaptures == 1
        && matches!(i.op, Op::EnvVal(0)) && matches!(b.term, Term::Return(x) if x == i.dst)
}

pub(super) fn plain(f: &Func, p: &FuncPred) -> bool {
    f.gk == GenKind::None && !f.is_init && !p.dead_fn && !p.check
        && p.hint.is_none() && p.rcon.is_none() && p.ctr_generic.is_none()
        && !p.contract.as_ref().is_some_and(|c| c.on_fail == crate::predict::contract::OnFail::Generic)
}

pub(super) fn counts(f: &LFunc) -> Vec<usize> {
    let mut uses = vec![0; f.tys.len()];
    for v in crate::emit_c::reads(f) {
        uses[v as usize] += 1;
    }
    uses
}

fn consumer(f: &LFunc, getters: &FxHashSet<DeclId>) -> Vec<(usize, DeclId)> {
    let uses = counts(f);
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    let mut out = vec![];
    for i in insts() {
        let LOp::Param(n) = i.op else { continue };
        if f.ptys.get(n as usize) != Some(&LTy::V) || uses[i.dst as usize] != 1
            || insts().any(|j| j.dst != i.dst && matches!(j.op, LOp::Param(m) if m == n))
        {
            continue;
        }
        for j in insts() {
            if let LOp::Opt(OOp::Call { d, env: Some(v), args, .. }) = &j.op
                && *v == i.dst && args.is_empty() && getters.contains(d)
            {
                out.push((n as usize, *d));
            }
        }
    }
    out
}

/// Only lower potential consumers for the summary, after all MIR transforms.
/// Store just the relevant cross-function facts in each caller's unit key.
pub(super) fn plan(fs: &[Func], ps: &mut Predictions, nothrow: &super::Nothrow) {
    let getters: FxHashSet<_> = fs.iter().filter(|f| getter(f) && ps.funcs.get(&f.id).is_some_and(|p| plain(f, p))).map(|f| f.id).collect();
    if getters.is_empty() { return; }
    let mut proven = FxHashMap::default();
    for f in fs {
        let Some(p) = ps.funcs.get(&f.id) else { continue };
        if f.rest || f.nparams == 0 || !plain(f, p)
            || !p.insts.values().any(|ip| matches!(ip, IPred::Direct(d) if getters.contains(d)))
        {
            continue;
        }
        let (l, _) = super::lower_fn(f, p, nothrow, 0);
        let facts = consumer(&l, &getters);
        if !facts.is_empty() { proven.insert(f.id, facts); }
    }
    if proven.is_empty() { return; }
    for f in fs {
        let Some(p) = ps.funcs.get_mut(&f.id) else { continue };
        if !plain(f, p) || !p.stack.is_empty() { continue; }
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        if !insts().any(|i| matches!(i.op, Op::MakeClosure(d, _) if getters.contains(&d))) { continue; }
        for i in insts() {
            let d = match (&i.op, p.insts.get(&i.dst)) {
                (Op::CallDirect(d, _), _) | (Op::Call(..) | Op::CallMethod(..), Some(IPred::Direct(d))) => *d,
                _ => continue,
            };
            if let Some(facts) = proven.get(&d) {
                p.getters.extend(facts.iter().map(|&(n, g)| (d, n, g)));
            }
        }
    }
}

pub(super) fn run(f: &mut LFunc, p: &FuncPred) {
    if p.getters.is_empty() { return; }
    let uses = counts(f);
    let mut budget = 2;
    for b in &mut f.blocks {
        for j in 0..b.insts.len() {
            let (prev, curr) = b.insts.split_at_mut(j);
            let LOp::Opt(OOp::Call { d, args, .. }) = &curr[0].op else { continue };
            for (n, &arg) in args.iter().enumerate() {
                if uses[arg as usize] != 1 { continue; }
                let Some(i) = prev.iter_mut().rev().take(8).find(|i| i.dst == arg) else { continue };
                if let LOp::MakeClosure(g, cells) = &i.op
                    && let &[v] = cells.as_slice()
                    && f.tys[v as usize] == LTy::V && matches!(i.exc, LExc::None)
                    && p.getters.contains(&(*d, n, *g))
                {
                    // LIR dst also names IterArray slots. Other stack passes
                    // (which use MIR ids) are excluded by plan().
                    i.op = LOp::Opt(OOp::GetterStk(*g, v, arg));
                    budget -= 1;
                    if budget == 0 { return; }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lir::{LBlock, LInst, LTerm};
    #[test]
    fn only_a_direct_environment_read_is_safe() {
        let d = DeclId(7);
        let mut getters = FxHashSet::default();
        getters.insert(d);
        let mut f = LFunc {
            nsites: 0, ncaptures: 0, id: DeclId(6), name: String::new(), nparams: 1, tys: vec![LTy::V; 2],
            is_init: false, once: false, loop_callee: false, kind: FnKind::Normal, rest: false, rest_local: false,
            inst_hint: 0, length: 1, ptys: vec![LTy::V], rty: LTy::V, locals: vec![], shapes: vec![], mods: vec![],
            hint: None, rcon: None, gk: GenKind::None, locs: vec![],
            blocks: vec![LBlock { params: vec![], insts: vec![
                LInst { dst: 0, op: LOp::Param(0), exc: LExc::None, src: 0 },
                LInst { dst: 1, op: LOp::Opt(OOp::Call { d, env: Some(0), this: None, args: vec![] }), exc: LExc::Ret, src: 0 },
            ], term: LTerm::Return(1) }],
        };
        assert_eq!(consumer(&f, &getters), vec![(0, d)]);
        f.blocks[0].term = LTerm::Return(0);
        assert!(consumer(&f, &getters).is_empty());
        f.blocks[0].term = LTerm::Return(1);
        f.blocks[0].insts[1].exc = LExc::To(0, vec![0]);
        assert!(consumer(&f, &getters).is_empty());
        f.blocks[0].insts[1].exc = LExc::Ret;
        for op in [
            OOp::Call { d, env: Some(0), this: Some(0), args: vec![] },
            OOp::Call { d: DeclId(8), env: Some(0), this: None, args: vec![] },
            OOp::CallMaybe { d, f: 0, this: None, args: vec![], ret: LTy::V },
        ] {
            f.blocks[0].insts[1].op = LOp::Opt(op);
            assert!(consumer(&f, &getters).is_empty());
        }
    }
}
