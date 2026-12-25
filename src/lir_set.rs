//! Scalarize a fresh Set until its second distinct key. The only consumers
//! are the already-specialized, inseparable calls of the built-in methods.
//! GPin supplies the exact constructor, including new.target. CallNativeS
//! supplies the pin/seal facts for each method (predict_natives.rs). The
//! receiver cannot acquire an own method because no other use is allowed.
//! No added pins and no reliance on source spelling or on a type annotation.
use crate::lir::{LFunc, LOp, LVal};
use crate::lir_opt::OOp;
use rustc_hash::{FxHashMap, FxHashSet};

const MAX: u32 = 8; // two tagged words per site, per activation

pub(super) fn run(f: &mut LFunc) {
    if f.gk != crate::hir::GenKind::None || f.is_init {
        return;
    }
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    let pinned: FxHashSet<_> = insts().filter_map(|i| match &i.op {
        LOp::Opt(OOp::Raw(name, args, true)) if name == "tsn2_gp_Set" && args.is_empty() => Some(i.dst),
        _ => None,
    }).collect();
    if pinned.is_empty() { return; }
    let counts = super::getter::counts(f);
    let mut receivers: FxHashMap<LVal, usize> = FxHashMap::default();
    for i in insts() {
        if let LOp::Opt(OOp::CallNativeS(_, name, o, _, args)) = &i.op
            && args.len() == 1
            && (*name == "tsn2_collm_has" || (*name == "tsn2_collm_sadd" && counts[i.dst as usize] == 0))
        {
            *receivers.entry(*o).or_default() += 1;
        }
    }
    // Count *occurrences*, including a second occurrence in the same call
    // (s.add(s)), terminators, phi arguments and exceptional successors.
    // Thus no reference to a previous evaluation can cross a new evaluation
    // of the same SSA definition. Each execution resets its own frame slot.
    let mut slots = FxHashMap::default();
    for i in insts() {
        if let LOp::Construct(c, args, nt, _) = &i.op
            && c == nt && pinned.contains(c) && args.is_empty()
            && receivers.get(&i.dst) == Some(&counts[i.dst as usize])
        {
            let slot = slots.len() as u32;
            slots.insert(i.dst, slot);
            if slot + 1 == MAX { break; }
        }
    }
    if slots.is_empty() { return; }
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        if let Some(&slot) = slots.get(&i.dst) {
            i.op = LOp::Opt(OOp::SmallSetNew(slot));
        } else if let LOp::Opt(OOp::CallNativeS(_, name, o, _, args)) = &i.op
            && let Some(&slot) = slots.get(o)
        {
            i.op = LOp::Opt(match *name {
                "tsn2_collm_has" => OOp::SmallSetHas(slot, args[0]),
                "tsn2_collm_sadd" => OOp::SmallSetAdd(slot, args[0]),
                _ => unreachable!(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeclId, FnKind, GenKind};
    use crate::lir::{LBlock, LExc, LInst, LTerm, LTy};

    fn sample() -> LFunc {
        let inst = |dst, op| LInst { dst, op, exc: LExc::Ret, src: 2 + dst };
        LFunc {
            nsites: 2, ncaptures: 0, id: DeclId(7), name: String::new(), nparams: 1, tys: vec![LTy::V; 5],
            is_init: false, once: false, loop_callee: false, kind: FnKind::Normal, rest: false, rest_local: false,
            inst_hint: 0, length: 1, ptys: vec![LTy::V], rty: LTy::V, locals: vec![], shapes: vec![], mods: vec![],
            hint: None, rcon: None, gk: GenKind::None, locs: vec![],
            blocks: vec![LBlock { params: vec![0], insts: vec![
                inst(1, LOp::Opt(OOp::Raw("tsn2_gp_Set".into(), vec![], true))),
                inst(2, LOp::Construct(1, vec![], 1, 0)),
                inst(3, LOp::Opt(OOp::CallNativeS(0, "tsn2_collm_sadd", 2, 1, vec![0]))),
                inst(4, LOp::Opt(OOp::CallNativeS(1, "tsn2_collm_has", 2, 2, vec![0]))),
            ], term: LTerm::Return(4) }],
        }
    }

    fn reject(change: impl FnOnce(&mut LFunc)) {
        let mut f = sample();
        change(&mut f);
        let before = format!("{f:?}");
        run(&mut f);
        assert_eq!(format!("{f:?}"), before);
    }

    #[test]
    fn exact_constructor_and_methods_only() {
        let mut f = sample();
        run(&mut f);
        let xs = &f.blocks[0].insts;
        assert!(matches!(xs[1].op, LOp::Opt(OOp::SmallSetNew(0))));
        assert!(matches!(xs[2].op, LOp::Opt(OOp::SmallSetAdd(0, 0))));
        assert!(matches!(xs[3].op, LOp::Opt(OOp::SmallSetHas(0, 0))));
        assert!(matches!(xs[3].exc, LExc::Ret));
        reject(|f| f.gk = GenKind::Async);
        reject(|f| f.blocks[0].insts[0].op = LOp::Param(0));
        reject(|f| f.blocks[0].insts[1].op = LOp::Construct(1, vec![], 0, 0));
        reject(|f| f.blocks[0].insts[1].op = LOp::Construct(1, vec![0], 1, 0));
        reject(|f| f.blocks[0].insts[3].op = LOp::Opt(OOp::CallNativeS(1, "tsn2_collm_del", 2, 2, vec![0])));
        reject(|f| f.blocks[0].insts[3].op = LOp::Opt(OOp::CallNativeS(1, "tsn2_collm_has", 2, 2, vec![])));
        reject(|f| f.blocks[0].insts[3].op = LOp::Opt(OOp::CallNativeSM("tsn2_collm_has", 0, 2, 2, vec![0])));
    }

    #[test]
    fn no_other_use_even_on_an_exception_edge() {
        for v in [2, 3] {
            reject(|f| f.blocks[0].term = LTerm::Return(v));
            reject(|f| f.blocks[0].term = LTerm::Jump(0, vec![v]));
            reject(|f| f.blocks[0].insts[3].exc = LExc::To(0, vec![v]));
            reject(|f| f.blocks[0].insts[3].op = LOp::Opt(OOp::CallNativeS(1, "tsn2_collm_has", 2, 2, vec![v])));
        }
        reject(|f| f.blocks[0].insts[2].op = LOp::Opt(OOp::CallNativeS(0, "tsn2_collm_sadd", 2, 1, vec![2])));
    }
}
