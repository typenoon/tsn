//! LIR verifier: representations must agree everywhere C would otherwise convert silently (a TsnV read as an int32, a double
//! passed where a TsnV is expected). Two checks, both compiler errors (no C is generated):
//! - `check` (per function, after specialization): every operation's operands have the representation the operation's C
//!   expects and its result the one the operation's C produces; block arguments match the target's parameters, returns the
//!   function's result representation, scalar-replacement locals their declared type. It also returns what the function's
//!   text assumes about other units: the direct-entry signature of every function it calls directly and the representation
//!   of every module variable it reads or writes.
//! - `link_check` (whole program, cached units included): those assumptions equal the callees' direct-entry signatures and
//!   the module variables' declared representations (`link` declares a variable typed when any unit keeps it unboxed).
use super::emit_c::Unit;
use super::hir::DeclId;
use super::lir::{LExc, LFunc, LOp, LTerm, LTy, LVal};
use super::lir_opt::OOp;

/// What a function's C text assumes about other units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assumed {
    /// direct calls: callee, argument representations, result representation
    pub calls: Vec<(DeclId, Vec<LTy>, LTy)>,
    /// module variables: representation of every read / write
    pub mods: Vec<(DeclId, LTy)>,
}

struct Ck<'a> {
    f: &'a LFunc,
    errs: Vec<String>,
    a: Assumed,
}

impl Ck<'_> {
    fn ty(&self, v: LVal) -> LTy {
        self.f.tys[v as usize]
    }
    fn want(&mut self, what: &str, v: LVal, t: LTy) {
        let have = self.ty(v);
        if have != t {
            self.errs.push(format!("{what}: v{v} is {have:?}, expected {t:?}"));
        }
    }
    fn all(&mut self, what: &str, vs: &[LVal], t: LTy) {
        for &v in vs {
            self.want(what, v, t);
        }
    }
    fn exc(&mut self, e: &LExc) {
        if let LExc::To(b, args) = e {
            self.edge("exception edge", *b, args);
        }
    }
    fn edge(&mut self, what: &str, b: u32, args: &[LVal]) {
        let ps = &self.f.blocks[b as usize].params;
        if ps.len() != args.len() {
            self.errs.push(format!("{what} to b{b}: {} arguments for {} parameters", args.len(), ps.len()));
            return;
        }
        for (&a, &p) in args.iter().zip(ps.iter()) {
            let t = self.ty(p);
            self.want(&format!("{what} to b{b}"), a, t);
        }
    }

    fn inst(&mut self, dst: LVal, op: &LOp) {
        use LTy::*;
        let d = self.ty(dst);
        let res = |ck: &mut Self, name: &str, t: LTy| {
            if d != t {
                ck.errs.push(format!("{name}: result v{dst} is {d:?}, the operation gives {t:?}"));
            }
        };
        match op {
            LOp::ConstF64(_) => res(self, "ConstF64", F64),
            LOp::ConstBool(_) => res(self, "ConstBool", Bool),
            LOp::ConstUndef | LOp::ConstNull | LOp::ConstStr(_) => res(self, "constant", V),
            LOp::Param(n) => {
                if let Some(&t) = self.f.ptys.get(*n as usize) {
                    res(self, "Param", t)
                }
            }
            LOp::BoxF64(a) => {
                self.want("BoxF64", *a, F64);
                res(self, "BoxF64", V)
            }
            LOp::BoxBool(a) => {
                self.want("BoxBool", *a, Bool);
                res(self, "BoxBool", V)
            }
            LOp::ToNumV(a) | LOp::ToNumMixV(a) => {
                self.want("ToNumV", *a, V);
                res(self, "ToNumV", F64)
            }
            LOp::BoolToF64(a) => {
                self.want("BoolToF64", *a, Bool);
                res(self, "BoolToF64", F64)
            }
            LOp::TruthyV(a) => {
                self.want("TruthyV", *a, V);
                res(self, "TruthyV", Bool)
            }
            LOp::TruthyF64(a) => {
                self.want("TruthyF64", *a, F64);
                res(self, "TruthyF64", Bool)
            }
            LOp::F64Bin(_, a, b) => {
                self.all("F64Bin", &[*a, *b], F64);
                res(self, "F64Bin", F64)
            }
            LOp::F64Cmp(_, a, b) => {
                self.all("F64Cmp", &[*a, *b], F64);
                res(self, "F64Cmp", Bool)
            }
            LOp::F64Neg(a) | LOp::F64BitNot(a) => {
                self.want("F64Neg", *a, F64);
                res(self, "F64Neg", F64)
            }
            LOp::BoolNot(a) => {
                self.want("BoolNot", *a, Bool);
                res(self, "BoolNot", Bool)
            }
            LOp::BoolEq(_, a, b) => {
                self.all("BoolEq", &[*a, *b], Bool);
                res(self, "BoolEq", Bool)
            }
            LOp::VAdd(a, b) => {
                self.all("VAdd", &[*a, *b], V);
                res(self, "VAdd", V)
            }
            LOp::VCmp(_, a, b) | LOp::VRel(_, a, b) => {
                self.all("VCmp", &[*a, *b], V);
                res(self, "VCmp", Bool)
            }
            LOp::VToStr(a) | LOp::VTypeof(a) => {
                self.want("VToStr", *a, V);
                res(self, "VToStr", V)
            }
            LOp::VIsNullish(a) => {
                self.want("VIsNullish", *a, V);
                res(self, "VIsNullish", Bool)
            }
            LOp::LoadMod(m) => self.a.mods.push((*m, d)),
            LOp::StoreMod(m, x) => {
                let t = self.ty(*x);
                self.a.mods.push((*m, t));
            }
            LOp::CallDirect(c, args) => {
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, d));
            }
            LOp::EvalMods(steps) => {
                for s in steps {
                    self.a.calls.push((s.func, Vec::new(), V));
                    if s.kind != super::hir::ModEvalKind::Guarded {
                        self.a.mods.push((s.flag, V));
                    }
                }
                res(self, "EvalMods", V)
            }
            LOp::ConsoleLog(args) | LOp::Native(_, args) | LOp::Rt(_, args) => self.all("runtime call argument", args, V),
            LOp::NewObj(_, _, vs) | LOp::NewArr(vs) => {
                self.all("literal value", vs, V);
                res(self, "literal", V)
            }
            LOp::GetIC(_, o, _) => {
                self.want("GetIC", *o, V);
                res(self, "GetIC", V)
            }
            LOp::SetIC(_, o, _, x) => self.all("SetIC", &[*o, *x], V),
            LOp::GetElemV(o, k) => {
                self.all("GetElemV", &[*o, *k], V);
                res(self, "GetElemV", V)
            }
            LOp::SetElemV(o, k, x) => self.all("SetElemV", &[*o, *k, *x], V),
            LOp::NewCell(x) => {
                self.want("NewCell", *x, V);
                res(self, "NewCell", Cell)
            }
            LOp::LoadCell(c) => {
                self.want("LoadCell", *c, Cell);
                res(self, "LoadCell", V)
            }
            LOp::StoreCell(c, x) => {
                self.want("StoreCell cell", *c, Cell);
                self.want("StoreCell value", *x, V)
            }
            LOp::EnvCell(_) => res(self, "EnvCell", Cell),
            LOp::EnvVal(_) => res(self, "EnvVal", V),
            LOp::MakeClosure(_, cells) => {
                for &c in cells {
                    if self.ty(c) != V {
                        self.want("MakeClosure", c, Cell);   // (a captured value: V, mir_capval.rs)
                    }
                }
                res(self, "MakeClosure", V)
            }
            LOp::FuncObj(_) => res(self, "FuncObj", V),
            LOp::Call(fv, t, args) => {
                self.all("Call", &[*fv, *t], V);
                self.all("Call argument", args, V);
                res(self, "Call", V)
            }
            LOp::Construct(fv, args, nt, _) => {
                self.all("Construct", &[*fv, *nt], V);
                self.all("Construct argument", args, V);
                res(self, "Construct", V)
            }
            LOp::CallMethodIC(_, o, _, args) => {
                self.want("CallMethodIC", *o, V);
                self.all("CallMethodIC argument", args, V);
                res(self, "CallMethodIC", V)
            }
            LOp::CallMethodElem(o, k, args) => {
                self.all("CallMethodElem", &[*o, *k], V);
                self.all("CallMethodElem argument", args, V);
                res(self, "CallMethodElem", V)
            }
            LOp::DelegateIter(a) => self.want("DelegateIter", *a, V),
            LOp::DelegateStep(it, k, v) => {
                self.all("DelegateStep", &[*it, *v], V);
                self.want("DelegateStep kind", *k, F64)
            }
            LOp::This | LOp::NewTarget | LOp::CatchValue | LOp::ResumeVal | LOp::GlobalIC(..) | LOp::RegExpLit(..) => res(self, "value", V),
            LOp::ResumeKind => res(self, "ResumeKind", F64),
            LOp::Opt(o) => self.opt(dst, d, o),
        }
    }

    fn opt(&mut self, dst: LVal, d: LTy, op: &OOp) {
        use LTy::*;
        let res = |ck: &mut Self, name: &str, t: LTy| {
            if d != t {
                ck.errs.push(format!("{name}: result v{dst} is {d:?}, the operation gives {t:?}"));
            }
        };
        match op {
            OOp::Unbox(t, a) => {
                self.want("Unbox", *a, V);
                res(self, "Unbox", *t)
            }
            OOp::Conv(from, to, a) => {
                self.want("Conv", *a, *from);
                res(self, "Conv", *to)
            }
            OOp::IntBin(_, a, b) => {
                self.all("IntBin", &[*a, *b], I64);
                res(self, "IntBin", I64)
            }
            OOp::BitBin(op, a, b) => {
                self.all("BitBin", &[*a, *b], I32);
                res(self, "BitBin", if *op == super::hir::BinOp::UShr { I64 } else { I32 })
            }
            OOp::ToI32(t, a) => {
                self.want("ToI32", *a, *t);
                res(self, "ToI32", I32)
            }
            OOp::IntNeg(a) => {
                self.want("IntNeg", *a, I64);
                res(self, "IntNeg", I64)
            }
            OOp::IntCmp(_, a, b) => {
                self.all("IntCmp", &[*a, *b], I64);
                res(self, "IntCmp", Bool)
            }
            OOp::LoadSlot(o, _, _) | OOp::GetGuard(_, o, _, _) => {
                self.want("slot load", *o, V);
                res(self, "slot load", V)
            }
            OOp::StoreSlot(o, _, _, x) | OOp::SetGuard(_, o, _, _, x) => self.all("slot store", &[*o, *x], V),
            OOp::ArrLen(o) => {
                self.want("ArrLen", *o, V);
                res(self, "ArrLen", I64)
            }
            OOp::TaLen(o) => {
                self.want("TaLen", *o, V);
                res(self, "TaLen", I64)
            }
            OOp::StrLen(o) => {
                self.want("StrLen", *o, V);
                res(self, "StrLen", I64)
            }
            OOp::ArrGet(o, k, _) => {
                self.want("ArrGet array", *o, V);
                self.want("ArrGet index", *k, I64);
                res(self, "ArrGet", V)
            }
            OOp::ArrSet(o, k, x, _) => {
                self.want("ArrSet array", *o, V);
                self.want("ArrSet index", *k, I64);
                self.want("ArrSet value", *x, V)
            }
            OOp::ArrGetD(o, k, _) | OOp::ArrGetShr(o, k) => {
                self.want("ArrGetD array", *o, V);
                self.want("ArrGetD key", *k, F64);
                res(self, "ArrGetD", V)
            }
            OOp::ArrGetIN(o, k, _) => {
                self.want("ArrGetIN array", *o, V);
                self.want("ArrGetIN key", *k, I64);
                res(self, "ArrGetIN", F64)
            }
            OOp::ArrGetDN(o, k, _) => {
                self.want("ArrGetDN array", *o, V);
                self.want("ArrGetDN key", *k, F64);
                res(self, "ArrGetDN", F64)
            }
            OOp::ArrGetV(o, k, _) => {
                self.want("ArrGetV array", *o, V);
                self.want("ArrGetV key", *k, V);
                res(self, "ArrGetV", V)
            }
            OOp::ArrSetV(o, k, x, _) => {
                self.want("ArrSetV array", *o, V);
                self.want("ArrSetV key", *k, V);
                self.want("ArrSetV value", *x, V)
            }
            OOp::ArrSetD(o, k, x, _) => {
                self.want("ArrSetD array", *o, V);
                self.want("ArrSetD key", *k, F64);
                self.want("ArrSetD value", *x, V)
            }
            OOp::ArrPush(o, x) => {
                self.all("ArrPush", &[*o, *x], V);
                res(self, "ArrPush", I64)
            }
            OOp::ArrGetFN(o, k) => {
                self.want("ArrGetFN array", *o, V);
                self.want("ArrGetFN index", *k, I64);
                res(self, "ArrGetFN", F64)
            }
            OOp::TaGet(o, k, _, n) => {
                self.want("TaGet array", *o, V);
                // (an index the range proof left a double or V: lir_opt.rs, I32/W form only with an integer index)
                let kt = self.ty(*k);
                self.want("TaGet index", *k, if (kt == F64 && *n < 2) || (kt == V && *n == 0) { kt } else { I64 });
                res(self, "TaGet", [V, F64, I32, I64][*n as usize])
            }
            OOp::TaSet(o, k, x, ek) => {
                self.want("TaSet array", *o, V);
                let kt = self.ty(*k);
                self.want("TaSet index", *k, if matches!(kt, F64 | V) { kt } else { I64 });
                let xt = match self.ty(*x) {
                    I64 if *ek <= 6 => I64,
                    V => V,
                    _ => F64,
                };
                self.want("TaSet value", *x, xt)
            }
            OOp::DvGet { o, off, off_ty, le_val, ret, .. } => {
                self.want("DvGet receiver", *o, V);
                self.want("DvGet offset", *off, *off_ty);
                if let Some(lv) = le_val {
                    self.want("DvGet le", *lv, V);
                }
                res(self, "DvGet", *ret)
            }
            OOp::ArrGetF(o, k) => {
                self.want("ArrGetF array", *o, V);
                self.want("ArrGetF index", *k, I64);
                res(self, "ArrGetF", V)
            }
            OOp::ArrSetF(o, k, x) => {
                self.want("ArrSetF array", *o, V);
                self.want("ArrSetF index", *k, I64);
                self.want("ArrSetF value", *x, F64)
            }
            OOp::ArrPushF(o, x) => {
                self.want("ArrPushF array", *o, V);
                self.want("ArrPushF value", *x, F64);
                res(self, "ArrPushF", I64)
            }
            OOp::NewLit(sh, slots, xs, _, _) => {
                // the allocation contract (tsn2_gc.h, noinit): every slot 0 .. cap-1 is stored, by this one operation
                self.all("NewLit", xs, V);
                let mut seen = vec![false; sh.keys.len()];
                for &k in slots {
                    if let Some(x) = seen.get_mut(k as usize) {
                        *x = true;
                    }
                }
                if slots.len() != xs.len() || slots.len() != sh.cap as usize || sh.keys.len() != sh.cap as usize || seen.iter().any(|x| !x) {
                    self.errs.push(format!("NewLit: {} values for {} slots of a class with {} keys and capacity {}", xs.len(), slots.len(), sh.keys.len(), sh.cap));
                }
                res(self, "NewLit", V)
            }
            OOp::LitTree(_) => res(self, "LitTree", V),
            OOp::GetterStk(_, v, _) => {
                self.want("GetterStk", *v, V);
                res(self, "GetterStk", V)
            }
            OOp::NewArrStk(xs, _, cap) => {
                self.all("NewArrStk", xs, V);
                if xs.len() > *cap as usize {
                    self.errs.push(format!("NewArrStk: {} values for capacity {cap}", xs.len()));
                }
                res(self, "NewArrStk", V)
            }
            OOp::NewArrF(xs) => {
                self.all("NewArrF", xs, F64);
                res(self, "NewArrF", V)
            }
            OOp::StrFn(_, ret, o, args) => {
                self.want("StrFn receiver", *o, V);
                for (t, x) in args {
                    self.want("StrFn argument", *x, *t);
                }
                res(self, "StrFn", *ret)
            }
            OOp::CallNative(_, o, args) => {
                self.want("CallNative receiver", *o, V);
                self.all("CallNative argument", args, V);
                res(self, "CallNative", V)
            }
            OOp::StartsWithCatM(m, o, _, parts) => {
                self.all("StartsWithCatM", &[*m, *o], V);
                self.all("StartsWithCatM part", parts, V);
                res(self, "StartsWithCatM", V)
            }
            OOp::StartsWithCat(site, o, parts) => {
                self.want("StartsWithCat receiver", *o, V);
                self.all("StartsWithCat part", parts, V);
                res(self, "StartsWithCat", if site.is_some() { V } else { Bool })
            }
            OOp::SmallSetNew(_) => res(self, "SmallSetNew", V),
            OOp::SmallSetHas(_, v) | OOp::SmallSetAdd(_, v) => {
                self.want("local Set key", *v, V);
                res(self, "local Set result", V)
            }
            OOp::CallNativeS(_, _, o, _, args) => {
                self.want("CallNativeS receiver", *o, V);
                self.all("CallNativeS argument", args, V);
                res(self, "CallNativeS", V)
            }
            OOp::CallNativeSM(_, m, o, _, args) => {
                self.all("CallNativeSM", &[*m, *o], V);
                self.all("CallNativeSM argument", args, V);
                res(self, "CallNativeSM", V)
            }
            OOp::LoadM(_, o, _, _) => {
                self.want("LoadM object", *o, V);
                res(self, "LoadM", V)
            }
            OOp::CallMF(f, o, _, args) => {
                self.all("CallMF", &[*f, *o], V);
                self.all("CallMF argument", args, V);
                res(self, "CallMF", V)
            }
            OOp::CallMDF(f, o, _, c, args, va, ret) => {
                self.all("CallMDF", &[*f, *o], V);
                self.all("CallMDF argument", va, V);
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, *ret));
                res(self, "CallMDF", V)
            }
            OOp::BorrowSet(_, o, _, _, a, b) => {
                self.all("BorrowSet", &[*o, *a, *b], V);
                res(self, "BorrowSet", V)
            }
            OOp::CallM(_, o, _, args) => {
                self.want("CallM object", *o, V);
                self.all("CallM argument", args, V);
                res(self, "CallM", V)
            }
            OOp::CallMD(_, o, _, c, args, va, ret) => {
                self.want("CallMD object", *o, V);
                self.all("CallMD argument", va, V);
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, *ret));
                res(self, "CallMD", V)
            }
            OOp::IterHere(_, _, v) | OOp::IterHereKV(_, v, _) => {
                self.want("IterHere value", *v, V);
                res(self, "IterHere", V)
            }
            OOp::Cat(vs) => {
                self.all("Cat value", vs, V);
                res(self, "Cat", V)
            }
            OOp::CatPart(_, v) => {
                self.want("CatPart value", *v, V);
                res(self, "CatPart", V)
            }
            OOp::TypeofIs(_, _, v) => {
                self.want("TypeofIs value", *v, V);
                res(self, "TypeofIs", Bool)
            }
            OOp::StrictEqNum(_, v, x) => {
                self.want("StrictEqNum value", *v, V);
                self.want("StrictEqNum number", *x, F64);
                res(self, "StrictEqNum", Bool)
            }
            OOp::ConstI32(_) => res(self, "ConstI32", I32),
            OOp::Trap(..) | OOp::Raw(..) => {}
            OOp::TyDebug(v, _) => {
                self.want("TyDebug", *v, V);
            }
            OOp::TyChk(t, v, _) => {
                self.want("TyChk", *v, V);
                res(self, "TyChk", *t)
            }
            OOp::MethodChk(o, _, _) | OOp::MethodChkN(o, _, _) => {
                self.want("MethodChk object", *o, V);
            }
            OOp::PrivGet(_, o, n) => {
                self.all("PrivGet", &[*o, *n], V);
                res(self, "PrivGet", V)
            }
            OOp::PrivSet(_, o, n, v) => {
                self.all("PrivSet", &[*o, *n, *v], V);
                res(self, "PrivSet", V)
            }
            OOp::GetM(_, o, _) => {
                self.want("GetM object", *o, V);
                res(self, "GetM", V)
            }
            OOp::InstGet { o, .. } => {
                self.want("InstGet object", *o, V);
                res(self, "InstGet", V)
            }
            OOp::InstSet { o, v, .. } => {
                self.want("InstSet object", *o, V);
                self.want("InstSet value", *v, V);
            }
            OOp::InstDef { o, kv, v, .. } => {
                self.want("InstDef object", *o, V);
                self.want("InstDef key", *kv, V);
                self.want("InstDef value", *v, V);
            }
            OOp::NewInst { d: c, ctor, args, ret, .. } => {
                self.want("NewInst constructor", *ctor, V);
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, *ret));
                res(self, "NewInst", V)
            }
            OOp::CallG { d: c, f, this, args, va, ret } => {
                self.all("CallG", &[*f, *this], V);
                self.all("CallG argument", va, V);
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, *ret));
                res(self, "CallG", V)
            }
            OOp::CallMaybe { d: c, f, this, args, ret } => {
                self.want("direct call function", *f, V);
                if let Some(t) = this {
                    self.want("direct call this", *t, V);
                }
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, *ret));
                res(self, "CallMaybe", *ret)
            }
            OOp::Call { d: c, env, this, args } => {
                if let Some(e) = env {
                    self.want("direct call function", *e, V);
                }
                if let Some(t) = this {
                    self.want("direct call this", *t, V);
                }
                let ts = args.iter().map(|&x| self.ty(x)).collect();
                self.a.calls.push((*c, ts, d));
            }
            OOp::LocalSet(n, x) => {
                let t = self.f.locals[*n as usize];
                self.want("LocalSet", *x, t)
            }
            OOp::ArrIter { d: c, arr, cb, init, ptys, ret, .. } => {
                self.want("ArrIter array", *arr, V);
                self.want("ArrIter callback", *cb, V);
                if let Some(x) = init {
                    self.want("ArrIter initial value", *x, V);
                }
                res(self, "ArrIter", V);
                self.a.calls.push((*c, ptys.clone(), *ret));
            }
            OOp::StrCharCode(o, k) => {
                self.want("StrCharCode", *o, V);
                self.want("StrCharCode index", *k, F64);
                res(self, "StrCharCode", F64)
            }
            OOp::MathFn(_, a) => {
                self.want("MathFn", *a, F64);
                res(self, "MathFn", F64)
            }
            OOp::MathFn2(_, a, b) => {
                self.want("MathFn2", *a, F64);
                self.want("MathFn2", *b, F64);
                res(self, "MathFn2", F64)
            }
            OOp::ToNumPrim(a) => {
                self.want("ToNumPrim", *a, V);
                res(self, "ToNumPrim", F64)
            }
            OOp::LocalGet(n) => {
                let t = self.f.locals[*n as usize];
                res(self, "LocalGet", t)
            }
        }
    }
}

/// Verify one function's LIR; the assumptions its text makes about other units.
pub fn check(f: &LFunc) -> Result<Assumed, String> {
    let mut ck = Ck { f, errs: Vec::new(), a: Assumed::default() };
    for (bi, b) in f.blocks.iter().enumerate() {
        for i in &b.insts {
            let n = ck.errs.len();
            ck.inst(i.dst, &i.op);
            ck.exc(&i.exc);
            for e in &mut ck.errs[n..] {
                *e = format!("b{bi}: {e} ({:?})", i.op);
            }
        }
        let n = ck.errs.len();
        match &b.term {
            LTerm::Jump(t, args) => ck.edge("jump", *t, args),
            LTerm::Branch(c, t, ta, e, ea) => {
                ck.want("branch condition", *c, LTy::Bool);
                ck.edge("branch", *t, ta);
                ck.edge("branch", *e, ea);
            }
            LTerm::Return(x) => ck.want("return", *x, f.rty),
            LTerm::Throw(x, e, _) => {
                ck.want("throw", *x, LTy::V);
                ck.exc(e);
            }
            LTerm::Yield(x, _) | LTerm::Await(x, _) => ck.want("yield / await", *x, LTy::V),
            LTerm::Unreachable => {}
        }
        for e in &mut ck.errs[n..] {
            *e = format!("b{bi} terminator: {e}");
        }
    }
    if let Some((c, _, ptys, rty, _)) = &f.hint {
        ck.a.calls.push((*c, ptys.clone(), *rty));
    }
    if let Some(r) = &f.rcon {
        ck.a.calls.push((r.id, f.ptys.clone(), f.rty));
    }
    if ck.errs.is_empty() {
        ck.a.calls.sort_by_key(|c| (c.0, format!("{:?}", (&c.1, c.2))));
        ck.a.calls.dedup();
        ck.a.mods.sort_by_key(|m| (m.0, format!("{:?}", m.1)));
        ck.a.mods.dedup();
        return Ok(ck.a);
    }
    ck.errs.truncate(20);
    Err(format!("v2: LIR verifier: function {} ({:?}):\n  {}", f.name, f.id, ck.errs.join("\n  ")))
}

/// Every unit's assumptions against the callees' signatures and the module variables' declared representations.
pub fn link_check(units: &[&Unit]) -> Result<(), String> {
    let sigs: rustc_hash::FxHashMap<DeclId, (&Vec<LTy>, LTy)> = units.iter().map(|u| (u.id, (&u.ptys, u.rty))).collect();
    // `link` declares a module variable with the type some unit keeps it unboxed in (else TsnV)
    let mut typed: std::collections::BTreeMap<DeclId, LTy> = std::collections::BTreeMap::new();
    let mut errs = Vec::new();
    for u in units {
        for &(d, t) in &u.mods {
            if let Some(&o) = typed.get(&d) {
                if o != t {
                    errs.push(format!("module variable {d:?} unboxed as {o:?} and as {t:?} ({})", u.name));
                }
            } else {
                typed.insert(d, t);
            }
        }
    }
    for u in units {
        for (c, args, r) in &u.assumed.calls {
            match sigs.get(c) {
                Some((ps, rt)) if *ps == args && rt == r => {}
                Some((ps, rt)) => errs.push(format!("{} calls {c:?} with ({args:?}) -> {r:?}, its direct entry is ({ps:?}) -> {rt:?}", u.name)),
                None => {}
            }
        }
        for &(d, t) in &u.assumed.mods {
            let decl = typed.get(&d).copied().unwrap_or(LTy::V);
            if decl != t {
                errs.push(format!("{} uses module variable {d:?} as {t:?}, it is declared {decl:?}", u.name));
            }
        }
    }
    if errs.is_empty() {
        return Ok(());
    }
    errs.sort();
    errs.dedup();
    errs.truncate(20);
    Err(format!("v2: LIR verifier (link):\n  {}", errs.join("\n  ")))
}
