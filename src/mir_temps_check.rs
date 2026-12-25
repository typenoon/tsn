//! Check a proposed replacement against the untouched SSA function. Independent
//! of the planner's use index, operand visitor and successor enumeration.
//! A value may cross a block by dominance, never by an edge argument. Thus
//! each use observes only this frame's latest execution of the definition.
//! See tools/fv/temps.md for the induction and the trusted premises.
use super::{Builtins, Kind, Plan};
use crate::hir::GenKind;
use crate::mir::{Const, Exc, Func, Op, Term};
use crate::predict::{FuncPred, IPred, Rep};

pub(super) fn accept(f: &Func, p: &FuncPred, bindings: &Builtins, plan: &Plan) -> bool {
    let v = plan.root;
    if !(1..=8).contains(&plan.len) || f.gk != GenKind::None || f.is_init || plan.uses.is_empty()
        || p.stack.contains_key(&v) || p.ro_mark.contains(&v) || p.dead_fn || p.check || p.ctr_generic.is_some() {
        return false;
    }
    let instructions = || f.blocks.iter().flat_map(|b| &b.insts);
    let definition = |x| instructions().find(|i| i.dst == x).map(|i| &i.op);
    let is_number = |x: u32| matches!(p.reps.get(x as usize), Some(Rep::F64 | Rep::I32 | Rep::I64));
    let fields = match (plan.kind, definition(v)) {
        (Kind::Array, Some(Op::NewArr(xs))) if xs.len() == plan.len && xs.iter().copied().all(is_number) => None,
        (Kind::Record, Some(Op::NewObj(ks, xs))) if xs.len() == plan.len && ks.len() == xs.len()
            && xs.iter().copied().all(is_number) && ks.iter().enumerate().all(|(j, k)| k != "__proto__" && !ks[..j].contains(k)) => Some(ks),
        (Kind::F32 | Kind::F64, Some(Op::Construct(c, args, t, _))) if c == t && args.len() == 1 => {
            if !matches!(definition(*c), Some(Op::LoadModVar(d)) if bindings.get(d) == Some(&plan.kind))
                || !matches!(definition(args[0]), Some(Op::Const(Const::Num(n))) if *n == plan.len as f64) {
                return false;
            }
            None
        }
        _ => return false,
    };
    let on_edge = |e: &Exc| matches!(e, Exc::To(_, args) if args.contains(&v));
    let mut matched = 0;
    for (bi, b) in f.blocks.iter().enumerate() {
        let block = bi as u32;
        let exits = match &b.term {
            Term::Jump(_, a) => a.contains(&v),
            Term::Branch(c, _, a, _, z) => *c == v || a.contains(&v) || z.contains(&v),
            Term::Throw(x, e, _) => *x == v || on_edge(e),
            Term::Return(x) => *x == v,
            Term::Await { .. } | Term::Yield { .. } => true,
            Term::Unreachable => false,
        };
        if exits { return false; }
        for (pos, i) in b.insts.iter().enumerate() {
            if on_edge(&i.exc) { return false; }
            let used = crate::predict::any_operand(&i.op, |x| x == v);
            if !used && i.dst != v { continue; }
            if p.dead_blocks.contains(&block) || p.traps.get(&block).is_some_and(|&j| pos >= j as usize) {
                return false;
            }
            if !used { continue; }
            matched += 1;
            let Some(replacement) = plan.uses.get(&i.dst) else { return false };
            if let IPred::TempTest(value) = replacement {
                if !matches!((&i.op, value), (Op::Truthy(_), true) | (Op::IsNullish(_), false)) { return false; }
                continue;
            }
            if let IPred::TempLength(n) = replacement {
                if plan.kind != Kind::Array || *n as usize != plan.len
                    || !matches!(&i.op, Op::GetProp(o, k) if *o == v && k == "length") {
                    return false;
                }
                continue;
            }
            let IPred::TempSlot(slot) = *replacement else { return false };
            if slot as usize >= plan.len { return false; }
            let key = fields.map(|ks| &ks[slot as usize]);
            let named = |k: &String| key == Some(k) || (plan.kind == Kind::Array && *k == slot.to_string());
            let (o, exact) = match &i.op {
                Op::GetProp(o, k) | Op::SetProp(o, k, _) => (o, named(k)),
                Op::GetElem(o, k) | Op::SetElem(o, k, _) => (o, match definition(*k) {
                    Some(Op::Const(Const::Num(n))) => key.is_none() && *n == slot as f64,
                    Some(Op::Const(Const::Str(k))) => named(k),
                    _ => false,
                }),
                _ => return false,
            };
            if *o != v || !exact { return false; }
            if let Op::SetProp(_, _, x) | Op::SetElem(_, _, x) = i.op
                && (x == v || !is_number(x)) { return false; }
            if matches!(plan.kind, Kind::F32 | Kind::F64)
                && p.insts.get(&i.dst) != Some(&IPred::Ta(if plan.kind == Kind::F32 { 7 } else { 8 })) {
                return false;
            }
        }
    }
    matched == plan.uses.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeclId, FnKind, HTy};
    use crate::mir::{Block, Inst, MTy};

    fn sample() -> (Func, FuncPred, Plan) {
        let ops = [
            Op::Const(Const::Num(0.0)),
            Op::Const(Const::Num(7.5)),
            Op::NewArr(vec![0, 1]),
            Op::SetElem(2, 0, 1),
            Op::GetElem(2, 0),
        ];
        let insts = ops.into_iter().enumerate().map(|(i, op)| Inst {
            dst: i as u32, op, hint: HTy::Other, exc: Exc::None, src: i as u32,
        }).collect();
        let f = Func {
            id: DeclId(42), name: "test".into(), nparams: 0, is_init: false, kind: FnKind::Normal,
            rest: false, inst_hint: 0, length: 0, ncaptures: 0, gk: GenKind::None, locs: vec![],
            blocks: vec![Block { params: vec![], insts, term: Term::Return(4) }],
            tys: vec![MTy::F64, MTy::F64, MTy::V, MTy::V, MTy::V],
        };
        let p = FuncPred::none(&f);
        let plan = Plan { root: 2, kind: Kind::Array, len: 2,
            uses: [(3, IPred::TempSlot(0)), (4, IPred::TempSlot(0))].into() };
        (f, p, plan)
    }

    #[test]
    fn rechecks_slot_proposals() {
        let (f, mut p, mut plan) = sample();
        let ok = |p: &FuncPred, plan: &Plan| accept(&f, p, &Builtins::default(), plan);
        assert!(ok(&p, &plan));
        p.traps.insert(0, 4);
        assert!(!ok(&p, &plan));
        p.traps.insert(0, 5);
        assert!(ok(&p, &plan));
        plan.uses.insert(4, IPred::TempSlot(1));
        assert!(!ok(&p, &plan));
        plan.uses.remove(&4);
        assert!(!ok(&p, &plan));
        plan.uses.insert(4, IPred::TempSlot(0));
        plan.kind = Kind::F32;
        assert!(!ok(&p, &plan));
        plan.kind = Kind::Array;
        p.reps[1] = Rep::V;
        assert!(!ok(&p, &plan));
    }

    #[test]
    fn rejects_hidden_aliases_and_exits() {
        let (mut f, p, plan) = sample();
        let ok = |f: &Func| accept(f, &p, &Builtins::default(), &plan);
        for term in [Term::Return(2), Term::Throw(2, Exc::Ret, 1), Term::Jump(0, vec![2]),
                     Term::Throw(1, Exc::To(0, vec![2]), 1), Term::Branch(1, 0, vec![], 0, vec![2])] {
            f.blocks[0].term = term;
            assert!(!ok(&f));
        }
        f.blocks[0].term = Term::Return(4);
        f.blocks[0].insts[3].exc = Exc::To(0, vec![2]);
        assert!(!ok(&f));
        f.blocks[0].insts[3].exc = Exc::Ret;
        assert!(ok(&f));
        for op in [Op::MakeClosure(DeclId(9), vec![2]), Op::StoreModVar(DeclId(9), 2),
                   Op::CallDirect(DeclId(9), vec![2]), Op::SetElem(2, 0, 2), Op::SetElem(2, 2, 1)] {
            f.blocks[0].insts[3].op = op;
            assert!(!ok(&f));
        }
    }
}
