//! String concatenation: `a + "-" + b + c` and template literals are one operation (OOp::Cat, rt/tsn2_cat.h: the result is
//! allocated once) instead of a string per `+`. An operand that may be an object or a symbol is made a primitive where its `+`
//! was (OOp::CatPart, with that `+`'s exception edge); only the copying is done at the end.
use super::lir::{LExc, LFunc, LInst, LOp, LTy, LVal, Strings};
use super::lir_opt::OOp;
use rustc_hash::{FxHashMap, FxHashSet};

struct Chains {
    /// additions whose result is a string: operands, block
    adds: FxHashMap<LVal, (LVal, LVal, usize)>,
    /// those whose only reader is another one
    inner: FxHashSet<LVal>,
    empty: FxHashSet<LVal>,
}

impl Chains {
    fn parts(&self, v: LVal, out: &mut Vec<LVal>) {
        let (a, b, _) = self.adds[&v];
        for x in [a, b] {
            if self.inner.contains(&x) {
                self.parts(x, out);
            } else if !self.empty.contains(&x) {
                out.push(x);
            }
        }
    }
}

pub fn run(f: &mut LFunc, strs: &Strings) {
    // what is a string, and (prim) what has no ToPrimitive to run
    let mut string: FxHashSet<LVal> = FxHashSet::default();
    let mut prim: FxHashSet<LVal> = FxHashSet::default();
    let mut empty: FxHashSet<LVal> = FxHashSet::default();
    let mut all: Vec<(LVal, LVal, LVal, usize)> = Vec::new();
    for (k, b) in f.blocks.iter().enumerate() {
        for i in &b.insts {
            match &i.op {
                // (a BigInt constant is a marked ConstStr: a primitive, not a string)
                LOp::ConstStr(s) if strs.list[*s as usize].starts_with(super::emit_c::BIGINT_MARK) => {
                    prim.insert(i.dst);
                }
                LOp::ConstStr(s) => {
                    string.insert(i.dst);
                    if strs.list[*s as usize].is_empty() {
                        empty.insert(i.dst);
                    }
                }
                LOp::VToStr(_) | LOp::VTypeof(_) => {
                    string.insert(i.dst);
                }
                LOp::BoxF64(_) | LOp::BoxBool(_) => {
                    prim.insert(i.dst);
                }
                LOp::VAdd(x, y) => all.push((i.dst, *x, *y, k)),
                _ => {}
            }
        }
    }
    if all.is_empty() || string.is_empty() {
        return;
    }
    loop {
        let n = string.len();
        for (d, x, y, _) in &all {
            if string.contains(x) || string.contains(y) {
                string.insert(*d);
            }
        }
        if string.len() == n {
            break;
        }
    }
    let mut uses: FxHashMap<LVal, u32> = FxHashMap::default();
    for v in super::emit_c::reads(f) {
        *uses.entry(v).or_default() += 1;
    }
    let edges: Vec<Vec<u32>> = f.blocks.iter().map(|b| super::emit_c::succs(b).iter().map(|x| x.0).collect()).collect();
    let hot = super::predict::on_cycle(&edges);
    let mut c = Chains { adds: all.iter().filter(|a| string.contains(&a.0)).map(|a| (a.0, (a.1, a.2, a.3))).collect(), inner: FxHashSet::default(), empty };
    for (x, y, k) in c.adds.values() {
        for o in [x, y] {
            // (in a loop only with what the same round of it made)
            if let Some(a) = c.adds.get(o)
                && uses[o] == 1
                && (a.2 == *k || !hot[*k])
            {
                c.inner.insert(*o);
            }
        }
    }
    let mut to_part: FxHashSet<LVal> = FxHashSet::default();
    for b in 0..f.blocks.len() {
        if !f.blocks[b].insts.iter().any(|i| c.adds.contains_key(&i.dst)) {
            continue;
        }
        let mut out: Vec<LInst> = Vec::with_capacity(f.blocks[b].insts.len() + 4);
        for mut i in std::mem::take(&mut f.blocks[b].insts) {
            let Some(&(x, y, _)) = c.adds.get(&i.dst) else {
                out.push(i);
                continue;
            };
            let inner = c.inner.contains(&i.dst);
            if !inner && !c.inner.contains(&x) && !c.inner.contains(&y) {
                if c.empty.contains(&x) && c.empty.contains(&y) {
                    i.op = LOp::Opt(OOp::Cat(vec![]));
                    i.exc = LExc::None;
                    out.push(i);
                    continue;
                }
                if c.empty.contains(&x) && string.contains(&y) {
                    i.op = LOp::Opt(OOp::Raw("$0".into(), vec![y], true));
                    i.exc = LExc::None;
                    out.push(i);
                    continue;
                }
                if c.empty.contains(&y) && string.contains(&x) {
                    i.op = LOp::Opt(OOp::Raw("$0".into(), vec![x], true));
                    i.exc = LExc::None;
                    out.push(i);
                    continue;
                }
                for o in [x, y] {
                    if uses[&o] == 1 && string.contains(&o) && !c.adds.contains_key(&o) {
                        to_part.insert(o);
                    }
                }
                i.op = LOp::Opt(OOp::Cat(vec![x, y]));
                out.push(i);
                continue;
            }
            for o in [x, y] {
                if uses[&o] == 1 && string.contains(&o) && !c.adds.contains_key(&o) {
                    to_part.insert(o);
                }
            }
            // (one operand is a string: at most the other one needs it)
            if let Some(&o) = [x, y].iter().find(|o| !string.contains(o) && !prim.contains(o)) {
                out.push(LInst { dst: o, op: LOp::Opt(OOp::CatPart(false, o)), exc: std::mem::replace(&mut i.exc, LExc::None), src: i.src });
                let d = f.tys.len() as LVal;
                f.tys.push(LTy::V);
                out.last_mut().unwrap().dst = d;
                let e = c.adds.get_mut(&i.dst).unwrap();
                if o == x {
                    e.0 = d;
                } else {
                    e.1 = d;
                }
            }
            if !inner {
                out.push(i);
            }
        }
        f.blocks[b].insts = out;
    }
    // the parts are known now
    for (&d, &(x, y, _)) in &c.adds {
        if !c.inner.contains(&d) && (c.inner.contains(&x) || c.inner.contains(&y)) {
            let mut p = Vec::new();
            c.parts(d, &mut p);
            if p.len() == 1 && string.contains(&p[0]) {
                to_part.remove(&p[0]);
            }
        }
    }
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        match &i.op {
            LOp::VAdd(..) if c.adds.contains_key(&i.dst) => {
                let mut p = Vec::new();
                c.parts(i.dst, &mut p);
                i.op = if p.len() == 1 && string.contains(&p[0]) {
                    LOp::Opt(OOp::Raw("$0".into(), vec![p[0]], true))
                } else {
                    LOp::Opt(OOp::Cat(p))
                };
                i.exc = LExc::None;
            }
            LOp::VToStr(x) if to_part.contains(&i.dst) => i.op = LOp::Opt(OOp::CatPart(true, *x)),
            _ => {}
        }
    }
}

pub(crate) fn prefix_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TSN_V2_NO_PREFIX").is_none())
}

/// A concatenation observed only by startsWith at position zero. Require a pinned
/// native, a single use (including exception arguments), and no intervening
/// instruction or exception check. CatPart conversions keep their original
/// positions. The fused operation retains the call's site and exception edge.
pub(crate) fn prefixes(f: &mut LFunc) {
    fn pair(cat: &LInst, call: &LInst) -> Option<OOp> {
        let LOp::Opt(OOp::Cat(parts)) = &cat.op else { return None };
        let &[x, y] = parts.as_slice() else { return None };
        if !matches!(cat.exc, LExc::None) {
            return None;
        }
        let (site, o) = match &call.op {
            LOp::Opt(OOp::CallNativeSM("tsn2_strp_startswith", m, o, k, a)) if a.as_slice() == [cat.dst] => {
                return Some(OOp::StartsWithCatM(*m, *o, *k, [x, y]));
            }
            LOp::Opt(OOp::CallNativeS(n, "tsn2_strp_startswith", o, k, a)) if a.as_slice() == [cat.dst] => (Some((*n, *k)), *o),
            LOp::Opt(OOp::StrFn("tsn2p_startswith", LTy::Bool, o, a)) if a.as_slice() == [(LTy::V, cat.dst)] => (None, *o),
            _ => return None,
        };
        Some(OOp::StartsWithCat(site, o, [x, y]))
    }

    let mut uses = None;
    for k in 0..f.blocks.len() {
        if !f.blocks[k].insts.windows(2).any(|w| pair(&w[0], &w[1]).is_some()) {
            continue;
        }
        let count = uses.get_or_insert_with(|| {
            let mut n = vec![0usize; f.tys.len()];
            for v in super::emit_c::reads(f) {
                n[v as usize] += 1;
            }
            n
        });
        let insts = &mut f.blocks[k].insts;
        let mut out: Vec<LInst> = Vec::with_capacity(insts.len());
        for mut i in std::mem::take(insts) {
            if let Some(cat) = out.last()
                && count[cat.dst as usize] == 1
                && let Some(op) = pair(cat, &i)
            {
                out.pop();
                i.op = LOp::Opt(op);
            }
            out.push(i);
        }
        *insts = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeclId, FnKind, GenKind};
    use crate::lir::{LBlock, LTerm};

    #[test]
    fn only_a_single_use_without_an_intervening_exception_check_fuses() {
        let inst = |dst, op| LInst { dst, op: LOp::Opt(op), exc: LExc::None, src: 10 + dst };
        let mut f = LFunc {
            nsites: 1, ncaptures: 0, id: DeclId(7), name: String::new(), nparams: 3, tys: vec![LTy::V; 5],
            is_init: false, once: false, loop_callee: false, kind: FnKind::Normal, rest: false, rest_local: false,
            inst_hint: 0, length: 3, ptys: vec![LTy::V; 3], rty: LTy::V, locals: vec![], shapes: vec![], mods: vec![],
            hint: None, rcon: None, gk: GenKind::None, locs: vec![],
            blocks: vec![LBlock { params: vec![0, 1, 2], insts: vec![
                inst(3, OOp::Cat(vec![1, 2])),
                inst(4, OOp::CallNativeS(0, "tsn2_strp_startswith", 0, 1, vec![3])),
            ], term: LTerm::Return(4) }],
        };
        let kept = |mut f: LFunc| {
            prefixes(&mut f);
            assert!(matches!(f.blocks[0].insts[0].op, LOp::Opt(OOp::Cat(_))));
        };
        f.blocks[0].insts[0].exc = LExc::Ret;
        kept(f.clone());
        f.blocks[0].insts[0].exc = LExc::None;
        f.blocks[0].insts[1].exc = LExc::To(0, vec![0, 1, 3]);
        kept(f.clone());
        f.blocks[0].insts[1].exc = LExc::Ret;
        f.blocks[0].term = LTerm::Return(3);
        kept(f.clone());
        f.blocks[0].term = LTerm::Return(4);
        for op in [
            OOp::CallNativeS(0, "tsn2_strp_endswith", 0, 1, vec![3]),
            OOp::CallNativeS(0, "tsn2_strp_startswith", 0, 1, vec![3, 1]),
            OOp::CallM(0, 0, 1, vec![3]),
        ] {
            let mut other = f.clone();
            other.blocks[0].insts[1].op = LOp::Opt(op);
            kept(other);
        }
        prefixes(&mut f);
        let [call] = f.blocks[0].insts.as_slice() else { panic!("expected fusion") };
        assert!(matches!(call.op, LOp::Opt(OOp::StartsWithCat(Some((0, 1)), 0, [1, 2]))));
        assert!(matches!(call.exc, LExc::Ret));
        assert_eq!((call.dst, call.src), (4, 14));
    }
}
