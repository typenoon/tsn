//! The method load of `o.m(args)` (MIR LoadMethod / LoadMethodElem, then the call that names it). JS gets the method, evaluates
//! the arguments, then calls what it got. `plan` finds the loads that need no instruction of their own:
//! - the call's prediction does not read the method (a proven target and a pure [[Get]], a native called as a C function), or
//! - nothing between the load and the call can run code, throw, write or read memory: the call's own expansion loads it.
//!
//! Any other load is emitted where JS does it, and the call takes its value.
use super::lir::{LOp, LTy, LVal, Sp};
use super::lir_opt::{LoadMK, OOp};
use super::mir::{self, Exc, Op, Term, ValId};
use super::predict::{FuncPred, IPred, Rep};
use rustc_hash::FxHashSet;

/// The load a method call names.
fn load_of(op: &Op) -> Option<ValId> {
    match op {
        Op::CallMethod(_, _, _, m) | Op::CallMethodElem(_, _, _, m) => *m,
        _ => None,
    }
}

/// The method loads that emit nothing.
pub(super) fn plan(m: &mir::Func, p: &FuncPred) -> FxHashSet<ValId> {
    let mut drop = FxHashSet::default();
    let mut any = false;
    for i in m.blocks.iter().flat_map(|b| b.insts.iter()) {
        let Some(l) = load_of(&i.op) else { continue };
        any = true;
        let unread = match p.insts.get(&i.dst) {
            Some(IPred::Direct(_)) => p.pure_loads.contains(&i.dst),
            // (receivers proven arrays / strings / the Math object, the built-in method never replaced)
            Some(IPred::ArrF64 | IPred::ArrPush | IPred::ArrIter(_) | IPred::StrNative(_) | IPred::GNative(_) | IPred::MathFn(_) | IPred::MathFnV(_) | IPred::StrCharCode | IPred::StrCharCodeI32 | IPred::StrElemIn) => true,
            // A guarded native can miss even if the successful test admits
            // primitives only. Keep the lookup before an effectful argument
            // for getters, nullish receivers and methods that can change.
            _ => false,
        };
        if unread {
            drop.insert(l);
        }
    }
    if !any {
        return drop;
    }
    let mut npred = vec![0u32; m.blocks.len()];
    npred[0] = 1;
    for b in &m.blocks {
        for (t, _) in mir::edges(b) {
            npred[t as usize] += 1;
        }
    }
    // walk each block backwards from the calls: the loads of the calls seen, dropped when only inert instructions lie between
    for (bi, b) in m.blocks.iter().enumerate() {
        for (k, i) in b.insts.iter().enumerate() {
            let Some(l) = load_of(&i.op) else { continue };
            if drop.contains(&l) {
                continue;
            }
            // (inside `try` every instruction that may throw ends its block: the load is the last one of the block before)
            let (mut cb, mut n) = (bi, k);
            let found = loop {
                let insts = &m.blocks[cb].insts[..n];
                match insts.iter().rposition(|x| x.dst == l || !inert(x, p, &drop)) {
                    Some(j) => break insts[j].dst == l,
                    None => {
                        if npred[cb] != 1 || !m.blocks[cb].params.is_empty() {
                            break false;
                        }
                        let Some(pb) = m.blocks.iter().position(|q| matches!(&q.term, Term::Jump(t, _) if *t as usize == cb)) else { break false };
                        cb = pb;
                        n = m.blocks[pb].insts.len();
                    }
                }
            };
            if found {
                drop.insert(l);
            }
        }
    }
    drop
}

/// Runs no code of the program, throws nothing, writes nothing, and reads nothing that a getter of the method could write.
fn inert(i: &mir::Inst, p: &FuncPred, drop: &FxHashSet<ValId>) -> bool {
    if matches!(i.op, Op::StoreCell(..) | Op::StoreModVar(..) | Op::LoadCell(_) | Op::LoadModVar(_) | Op::Builtin(..)) {
        return false;
    }
    if matches!(i.exc, Exc::None) || drop.contains(&i.dst) {
        return true;
    }
    match (&i.op, p.insts.get(&i.dst)) {
        // A literal with a compiled matcher is well-formed (tsn2_re_compile
        // skips syntax validation). Its creation cannot execute user code.
        // Leave other patterns at their original exception point.
        (Op::RegExpLit(pattern, flags), _) => super::regex_c::mark(pattern, flags).is_some(),
        // (made inside the comparison / search that uses it: nothing runs here)
        (Op::GetElem(..), Some(IPred::StrElemEq)) => true,
        (Op::GetProp(..), Some(IPred::StrLen | IPred::TaLen)) | (Op::Bin(..), Some(IPred::NumPrim)) | (Op::CallMethod(..), Some(IPred::MathFn(_) | IPred::StrCharCode | IPred::StrCharCodeI32)) => true,
        _ => super::lir_pure::mir_pure(Some(p), i),
    }
}

/// The value of a call's method load, when the load was emitted.
pub(super) fn loaded(s: &Sp, m: Option<ValId>) -> Option<LVal> {
    m.filter(|m| !s.opt.mload.contains(m)).map(|m| s.map[m as usize])
}

/// LIR of a load, and of the calls that only differ from `o.m()` in where the method comes from. True: handled.
pub(super) fn inst(s: &mut Sp, i: &mir::Inst) -> bool {
    let set = |s: &mut Sp, l: LVal| s.map[i.dst as usize] = l;
    match &i.op {
        Op::LoadMethod(..) | Op::LoadMethodElem(..) if s.opt.mload.contains(&i.dst) => {
            let u = s.push(LTy::V, LOp::ConstUndef);
            set(s, u);
            true
        }
        // (a target proven for every object receiver, the receiver maybe undefined / null: only the test that throws)
        Op::LoadMethod(o, k) if call_of(s, i.dst).is_some_and(|(c, p)| matches!(p, IPred::Direct(_)) && s.pred.null_loads.contains(&c)) => {
            let Some((_, IPred::Direct(d))) = call_of(s, i.dst) else { unreachable!() };
            let d = *d;
            let ov = s.to(*o, LTy::V);
            let ki = s.strs.intern(k);
            let l = s.push(LTy::V, LOp::Opt(OOp::MethodChkN(ov, ki, d)));
            set(s, l);
            true
        }
        Op::LoadMethod(o, k) => {
            let ov = s.to(*o, LTy::V);
            let (site, ki) = (s.site(), s.strs.intern(k));
            // (a prediction of any kind, or an index key: as the read of a property would be)
            let pic = !super::predict::is_index_key(k);
            let mk = match call_pred(s, i.dst) {
                Some(IPred::StrMaybe(f) | IPred::DateMaybe(f)) => LoadMK::Test(super::lir_opt::native_test(f)),
                _ if s.pred.str_recv.contains(&i.dst) => LoadMK::Str,
                _ => LoadMK::Plain,
            };
            let l = s.push(LTy::V, if pic { LOp::Opt(OOp::LoadM(site, ov, ki, mk)) } else { LOp::GetIC(site, ov, ki) });
            set(s, l);
            true
        }
        Op::LoadMethodElem(o, k) => {
            let l = if let Some(IPred::DirectMaybe(_) | IPred::Arr) = call_pred(s, i.dst)
                && matches!(s.pred.reps[*k as usize], Rep::F64 | Rep::I32 | Rep::I64)
            {
                let ov = s.to(*o, LTy::V);
                let kv = s.to(*k, LTy::F64);
                s.push(LTy::V, LOp::Opt(OOp::ArrGetD(ov, kv, false)))
            } else {
                let ov = s.to(*o, LTy::V);
                let kv = s.to(*k, LTy::V);
                s.push(LTy::V, LOp::GetElemV(ov, kv))
            };
            set(s, l);
            true
        }
        _ => false,
    }
}

/// The call a load belongs to and its prediction.
fn call_of<'a>(s: &Sp<'a>, l: ValId) -> Option<(ValId, &'a IPred)> {
    let c = s.m.blocks.iter().flat_map(|b| b.insts.iter()).find(|x| load_of(&x.op) == Some(l))?;
    Some((c.dst, s.pred.insts.get(&c.dst)?))
}

/// The prediction of the call a load belongs to.
fn call_pred<'a>(s: &Sp<'a>, l: ValId) -> Option<&'a IPred> {
    let c = s.m.blocks.iter().flat_map(|b| b.insts.iter()).find(|x| load_of(&x.op) == Some(l))?;
    s.pred.insts.get(&c.dst)
}

/// The generic call of a method that was loaded.
pub(super) fn call(s: &mut Sp, op: &Op) -> Option<LOp> {
    let l = loaded(s, load_of(op))?;
    match op {
        Op::CallMethod(o, k, args, _) => {
            let ov = s.to(*o, LTy::V);
            let a = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            Some(LOp::Opt(OOp::CallMF(l, ov, s.strs.intern(k), a)))
        }
        Op::CallMethodElem(o, _, args, _) => {
            let ov = s.to(*o, LTy::V);
            let a = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            Some(LOp::Call(l, ov, a))
        }
        _ => None,
    }
}
