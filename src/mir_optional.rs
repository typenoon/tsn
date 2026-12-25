//! Optional, read-only record results. A single literal arrives at a
//! presence test alongside null/undefined. Only the marker crosses the
//! original edge. Values in the record stay boxed in this invocation's
//! locals, so a field can itself be a reference or a captured value.
use crate::hir::{GenKind, Prim};
use crate::mir::{self, BlockId, Const, Exc, Func, Inst, Op, Term, ValId};
use crate::predict::{self, FuncPred, IPred, Rep};
use std::collections::BTreeMap;

type Reads = BTreeMap<ValId, u32>;

pub(super) fn propose(
    f: &Func, p: &FuncPred, root: &Inst, keys: &[String], defs: &[Option<&Inst>], slots: usize, (to, pos): (BlockId, usize),
) -> Option<Result<Reads, &'static str>> {
    let v = root.dst;
    let join = &f.blocks[to as usize];
    let param = *join.params.get(pos)?;
    let Term::Branch(c, ..) = join.term else { return None };
    if !matches!(defs[c as usize]?.op, Op::Truthy(x) | Op::IsNullish(x) if x == param) {
        return None;
    }
    if slots + keys.len() > 32 {
        return Some(Err("the per-function local slot budget is exhausted"));
    }
    let mut reads = Reads::new();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        let Op::GetProp(o, k) = &i.op else { continue };
        if *o != param && !matches!(defs[*o as usize].map(|d| &d.op),
            Some(Op::Prim(Prim::RequireObjectCoercible, xs)) if xs.as_slice() == [param]) {
            continue;
        }
        let Some(slot) = keys.iter().position(|x| x == k) else {
            return Some(Err("the record may not have this own field"));
        };
        reads.insert(i.dst, slot as u32);
    }
    Some(if accept(f, p, v, to, pos, &reads) {
        Ok(reads)
    } else {
        Err("could not prove exclusive, guarded reads of a single optional record")
    })
}

// Reconstruct the join, guard polarity, aliases and *all* uses from raw SSA.
// The check never trusts the planner's definition index or a type annotation.
fn accept(f: &Func, p: &FuncPred, root: ValId, to: BlockId, pos: usize, reads: &Reads) -> bool {
    if to == 0 || f.gk != GenKind::None || f.is_init || p.dead_fn || p.check || p.ctr_generic.is_some()
        || reads.is_empty() || p.stack.contains_key(&root) || p.ro_mark.contains(&root) {
        return false;
    }
    let Some(join) = f.blocks.get(to as usize) else { return false };
    let Some(&obj) = join.params.get(pos) else { return false };
    let Term::Branch(test, yes, _, no, _) = join.term else { return false };
    let Some(guard) = join.insts.iter().find(|i| i.dst == test) else { return false };
    let absent = match guard.op {
        Op::Truthy(x) if x == obj => no,
        Op::IsNullish(x) if x == obj => yes,
        _ => return false,
    };
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    let Some(Inst { op: Op::NewObj(keys, values), exc: Exc::None, .. }) = insts().find(|i| i.dst == root)
        else { return false };
    if !(1..=8).contains(&keys.len()) || keys.len() != values.len()
        || keys.iter().enumerate().any(|(i,k)| k == "__proto__" || keys[..i].contains(k))
        || !matches!(p.insts.get(&root), Some(IPred::NewLit(sh)) if sh.keys == *keys) {
        return false;
    }

    // One hop of destructuring. The coercion itself stays in the program.
    let mut refs = vec![false; f.tys.len()];
    refs[obj as usize] = true;
    refs[root as usize] = true;
    for i in insts() {
        if let Op::Prim(Prim::RequireObjectCoercible, xs) = &i.op && xs.as_slice() == [obj] {
            refs[i.dst as usize] = true;
        }
    }
    let held = |v: ValId| refs[v as usize];
    let contains = |args: &[ValId]| args.iter().copied().any(held);
    let bad_exc = |e: &Exc| matches!(e, Exc::To(t, a) if *t == to || contains(a));
    if refs.iter().enumerate().any(|(v, &r)| r && (p.reps[v] != Rep::V || p.ro_mark.contains(&(v as u32)))) {
        return false;
    }
    // A read must require the present edge on the most recent visit. Walk
    // everything possible from entry AND the merge with just that edge cut.
    // Include exception transfers, including those before the branch.
    let mut unsafe_block = vec![false; f.blocks.len()];
    let mut work = vec![0, to];
    while let Some(bi) = work.pop() {
        if std::mem::replace(&mut unsafe_block[bi as usize], true) { continue; }
        if bi == to {
            work.push(absent);
            for i in &join.insts {
                if let Exc::To(t, _) = i.exc { work.push(t); }
            }
        } else {
            work.extend(mir::edges(&f.blocks[bi as usize]).into_iter().map(|(t, _)| t));
        }
    }

    let mut seen_root = false;
    let mut seen_empty = false;
    let mut matched = 0;
    for (bi, b) in f.blocks.iter().enumerate() {
        match &b.term {
            Term::Jump(t, args) if *t == to => {
                let Some(&a) = args.get(pos) else { return false };
                if args.iter().enumerate().any(|(j,&x)| j != pos && held(x)) { return false; }
                if a == root {
                    // There is no intervening use of an old record between
                    // overwriting the locals and re-entering the guard.
                    if seen_root || !b.insts.last().is_some_and(|i| i.dst == root) { return false; }
                    seen_root = true;
                } else {
                    if !insts().any(|i| i.dst == a && matches!(i.op, Op::Const(Const::Null | Const::Undef))) {
                        return false;
                    }
                    seen_empty = true;
                }
            }
            Term::Jump(_, a) if contains(a) => return false,
            Term::Branch(c, t, a, u, z) if *t == to || *u == to || held(*c) || contains(a) || contains(z) => return false,
            Term::Return(x) if held(*x) => return false,
            Term::Throw(x, e, _) if held(*x) || bad_exc(e) => return false,
            Term::Yield { .. } | Term::Await { .. } => return false,
            _ => {}
        }
        for (k,i) in b.insts.iter().enumerate() {
            if bad_exc(&i.exc) { return false; }
            let uses = predict::any_operand(&i.op, held);
            if !uses && i.dst != root { continue; }
            if p.dead_blocks.contains(&(bi as u32)) || p.traps.get(&(bi as u32)).is_some_and(|&n| k >= n as usize) {
                return false;
            }
            if !uses || i.dst == test { continue; }
            if unsafe_block[bi] { return false; }
            match &i.op {
                Op::Prim(Prim::RequireObjectCoercible, xs) if xs.as_slice() == [obj] => {}
                Op::GetProp(x, key) if *x != root => {
                    let Some(&slot) = reads.get(&i.dst) else { return false };
                    if keys.get(slot as usize) != Some(key) { return false; }
                    matched += 1;
                }
                _ => return false,
            }
        }
    }
    seen_root && seen_empty && matched == reads.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeclId, FnKind, HTy};
    use crate::mir::{Block, MTy};
    use crate::predict::Shape;

    fn sample() -> (Func, FuncPred) {
        let inst = |dst, op| Inst { dst, op, hint: HTy::Other, exc: Exc::None, src: dst };
        let block = |insts, term| Block { params: vec![], insts, term };
        let keys = vec!["x".into(), "y".into()];
        let blocks = vec![
            block(vec![inst(0, Op::Param(0)), inst(1, Op::Truthy(0))], Term::Branch(1, 1, vec![], 2, vec![])),
            block(vec![inst(2, Op::NewObj(keys.clone(), vec![0, 0]))], Term::Jump(3, vec![2])),
            block(vec![inst(3, Op::Const(Const::Null))], Term::Jump(3, vec![3])),
            Block { params: vec![4], insts: vec![inst(5, Op::Truthy(4))], term: Term::Branch(5, 4, vec![], 5, vec![]) },
            block(vec![inst(6, Op::Prim(Prim::RequireObjectCoercible, vec![4])), inst(7, Op::GetProp(6, "y".into()))], Term::Return(7)),
            block(vec![], Term::Return(0)),
        ];
        let f = Func {
            id: DeclId(42), name: "test".into(), nparams: 1, is_init: false, kind: FnKind::Normal,
            rest: false, inst_hint: 0, length: 1, ncaptures: 0, gk: GenKind::None, locs: vec![],
            blocks, tys: vec![MTy::V, MTy::Bool, MTy::V, MTy::V, MTy::V, MTy::Bool, MTy::V, MTy::V],
        };
        let mut p = FuncPred::none(&f);
        p.insts.insert(2, IPred::NewLit(Shape { cap: 2, keys }));
        (f, p)
    }

    #[test]
    fn guarded_reads_only() {
        let (mut f, p) = sample();
        let ok = |f: &Func| accept(f, &p, 2, 3, 0, &[(7, 1)].into());
        assert!(ok(&f));
        assert!(!accept(&f, &p, 2, 3, 0, &[(7, 0)].into()));
        assert!(!accept(&f, &p, 2, 3, 0, &[(7, 1), (6, 1)].into()));
        f.blocks[3].insts[0].op = Op::IsNullish(4);
        assert!(!ok(&f));
        f.blocks[3].term = Term::Branch(5, 5, vec![], 4, vec![]);
        assert!(ok(&f));
        f.blocks[5].term = Term::Jump(4, vec![]);
        assert!(!ok(&f));
        f.blocks[5].term = Term::Throw(0, Exc::To(4, vec![]), 0);
        assert!(!ok(&f));
    }

    #[test]
    fn no_extra_observers() {
        let (f, p) = sample();
        let ok = |f: &Func| accept(f, &p, 2, 3, 0, &[(7, 1)].into());
        assert!(ok(&f));
        for v in [2, 4, 6] {
            let mut bad = f.clone();
            bad.blocks[4].term = Term::Return(v);
            assert!(!ok(&bad));
            bad.blocks[4].term = Term::Throw(7, Exc::To(5, vec![v]), 0);
            assert!(!ok(&bad));
            bad.blocks[4].term = Term::Return(7);
            bad.blocks[4].insts[1].exc = Exc::To(5, vec![v]);
            assert!(!ok(&bad));
        }
        let mut other = f.clone();
        other.blocks[2].insts[0].op = Op::Param(0);
        assert!(!ok(&other));
        let mut late = f.clone();
        late.blocks[1].insts.push(Inst {dst: 8, op: Op::Const(Const::Undef), hint: HTy::Other, exc: Exc::None, src: 0});
        late.tys.push(MTy::V);
        assert!(!ok(&late));
    }
}
