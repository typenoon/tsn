//! LIR: how values sit in the machine (docs/design-v2-ir.md §4). SSA with machine types; produced from MIR by
//! specialization (each MIR operation picks one expansion from its operand representations and the predictions), then
//! optimized, then emitted. The slice has no predictions yet: representations come from MIR types only.
use super::hir::{BinOp, Builtin, DeclId, UnOp};
use super::mir::{self, Const, MTy, Op, Term};
use super::predict::{FuncPred, Rep, Shape};

#[path = "lir_exc.rs"]
mod exc;
pub use exc::LExc;

pub type LVal = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LTy {
    F64,
    Bool,
    V,
    Cell,
    /// integers proven by range analysis (predict.rs)
    I32,
    I64,
}

#[derive(Clone, Debug)]
pub enum LOp {
    ConstF64(f64),
    ConstBool(bool),
    /// undefined / null
    ConstUndef,
    ConstNull,
    /// index into the program's string constant table
    ConstStr(u32),
    Param(u32),
    // representation changes
    BoxF64(LVal),
    BoxBool(LVal),
    /// ToNumber of a value (fast path: already a number)
    ToNumV(LVal),
    /// ToNumber of a Number operation's operand next to a known Number (a BigInt: TypeError, mixing types)
    ToNumMixV(LVal),
    BoolToF64(LVal),
    TruthyV(LVal),
    TruthyF64(LVal),
    // unboxed operations
    F64Bin(BinOp, LVal, LVal),
    F64Cmp(BinOp, LVal, LVal),
    F64Neg(LVal),
    F64BitNot(LVal),
    BoolNot(LVal),
    BoolEq(bool, LVal, LVal),
    // generic operations on values (runtime library)
    VAdd(LVal, LVal),
    VCmp(BinOp, LVal, LVal),
    /// `instanceof` / `in` (runtime)
    VRel(BinOp, LVal, LVal),
    VToStr(LVal),
    VTypeof(LVal),
    VIsNullish(LVal),
    LoadMod(DeclId),
    StoreMod(DeclId, LVal),
    CallDirect(DeclId, Vec<LVal>),
    EvalMods(Vec<super::hir::ModStep>),
    ConsoleLog(Vec<LVal>),
    /// `__tsn2_xxx(args...)` (rt/tsn2_node.h)
    Native(String, Vec<LVal>),
    /// object literal at site n: interned key indices, values
    NewObj(u32, Vec<u32>, Vec<LVal>),
    /// generic [[Get]]/[[Set]] through the inline cache of site n (key: interned string index)
    GetIC(u32, LVal, u32),
    SetIC(u32, LVal, u32, LVal),
    GetElemV(LVal, LVal),
    SetElemV(LVal, LVal, LVal),
    NewCell(LVal),
    LoadCell(LVal),
    StoreCell(LVal, LVal),
    EnvCell(u32),
    /// an environment slot holding a value (mir_capval.rs)
    EnvVal(u32),
    MakeClosure(DeclId, Vec<LVal>),
    FuncObj(DeclId),
    /// [[Call]](f, this, args)
    Call(LVal, LVal, Vec<LVal>),
    /// [[Construct]](f, args, newTarget), callee text index (string table) for the error message
    Construct(LVal, Vec<LVal>, LVal, u32),
    NewTarget,
    /// a runtime entry on generic values: `name(args...)` → TsnV
    Rt(&'static str, Vec<LVal>),
    /// method call through the inline cache of site n
    CallMethodIC(u32, LVal, u32, Vec<LVal>),
    CallMethodElem(LVal, LVal, Vec<LVal>),
    NewArr(Vec<LVal>),
    This,
    // ---- exceptions, generators, async (lir_exc.rs) ----
    CatchValue,
    ResumeKind,
    ResumeVal,
    DelegateIter(LVal),
    DelegateStep(LVal, LVal, LVal),
    /// [[Get]] on the global object through the inline cache of site n (name: string index)
    GlobalIC(u32, u32),
    /// regular expression literal at site n: source (string index), flags (string index), one object per site (lir_opt.rs re_shared)
    RegExpLit(u32, u32, u32, bool),
    /// specializations from predictions (lir_opt.rs)
    Opt(super::lir_opt::OOp),
}

#[derive(Clone, Debug)]
pub struct LInst {
    pub dst: LVal,
    pub op: LOp,
    /// may throw: check the pending-exception flag after it (decision §8.1)
    pub exc: LExc,
    /// source offset (index into LFunc.locs by offset) for error locations
    pub src: u32,
}

#[derive(Clone, Debug)]
pub enum LTerm {
    Jump(u32, Vec<LVal>),
    Branch(LVal, u32, Vec<LVal>, u32, Vec<LVal>),
    Return(LVal),
    Unreachable,
    /// throw (source offset; u32::MAX = rethrow keeping the location)
    Throw(LVal, LExc, u32),
    /// suspend the generator / async function: resume continues at the block
    Yield(LVal, u32),
    Await(LVal, u32),
}

#[derive(Clone, Debug)]
pub struct LBlock {
    pub params: Vec<LVal>,
    pub insts: Vec<LInst>,
    pub term: LTerm,
}

#[derive(Clone, Debug)]
pub struct LFunc {
    /// number of inline-cache / literal sites (named per function: deterministic)
    pub nsites: u32,
    pub ncaptures: u32,
    pub id: DeclId,
    pub name: String,
    pub nparams: u32,
    pub blocks: Vec<LBlock>,
    pub tys: Vec<LTy>,
    pub is_init: bool,
    /// no loop may run it (predict_hot.rs; driver.rs compile_fn)
    pub once: bool,
    /// a loop calls it directly (predict_hot.rs `loop_callees`; driver.rs compile_fn)
    pub loop_callee: bool,
    pub kind: crate::hir::FnKind,
    pub rest: bool,
    /// the rest array never outlives the call (`rest_local`): the [[Call]] / [[Construct]] entries make it on the C stack
    pub rest_local: bool,
    pub inst_hint: u32,
    pub length: u32,
    /// direct-entry signature: parameter and result representations (predict.rs `Sig`)
    pub ptys: Vec<LTy>,
    pub rty: LTy,
    /// mutable locals (scalar-replaced fields)
    pub locals: Vec<LTy>,
    /// hidden classes the code names (defined by `link`)
    pub shapes: Vec<Shape>,
    /// module variables kept unboxed, with their representation (declared by `link`)
    pub mods: Vec<(DeclId, LTy)>,
    /// AGO hint: (clone, hinted kinds per parameter, clone parameter and result types): entry check in this function
    pub hint: Option<(DeclId, Vec<u8>, Vec<LTy>, LTy, bool)>,
    /// receiver-contract clone (predict_rcon.rs): entry check in this function, the clone has this function's signature
    pub rcon: Option<super::predict::rcon::Rcon>,
    pub gk: crate::hir::GenKind,
    pub locs: Vec<mir::Loc>,
}

/// String constants shared by the program's functions (content-addressed by text when emitted).
#[derive(Default)]
pub struct Strings {
    pub list: Vec<String>,
    index: rustc_hash::FxHashMap<String, u32>,
}
impl Strings {
    pub fn intern(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        self.list.push(s.to_string());
        let i = (self.list.len() - 1) as u32;
        self.index.insert(s.to_string(), i);
        i
    }
}

pub(super) struct Sp<'a> {
    pub(super) m: &'a mir::Func,
    pub(super) out: LFunc,
    /// MIR value → LIR value (its representation: the prediction's, or MIR's type)
    pub(super) map: Vec<LVal>,
    pub(super) cur: usize,
    pub(super) strs: &'a mut Strings,
    pub(super) pred: &'a FuncPred,
    pub(super) opt: super::lir_opt::State,
    /// functions proven not to throw (throws summary): direct calls of them need no check
    pub(super) nothrow: &'a rustc_hash::FxHashSet<DeclId>,
    /// TSN_V2_OPT=assume: values a point assumes one hidden class of (assume.rs)
    pub(super) asm: rustc_hash::FxHashMap<mir::ValId, std::rc::Rc<super::assume::Hc>>,
    /// BigInt temporaries (lir_big.rs)
    pub(super) big: super::lir_big::Plan,
}

pub fn rep_lty(r: Rep) -> LTy {
    match r {
        Rep::V => LTy::V,
        Rep::F64 => LTy::F64,
        Rep::Bool => LTy::Bool,
        Rep::I32 => LTy::I32,
        Rep::I64 => LTy::I64,
        Rep::Cell => LTy::Cell,
    }
}

/// A rest parameter whose array is only read: `.length`, element reads (`args[i]`), and (when `iter_ok` — `Array.prototype[Symbol.iterator]`
/// intact — and the iterator record fits in `lir_iter::MAX` stack `IterHere` slots) local `for-of` / destructuring iteration
/// (`GetIterator` + `IterStep`/`IterValue`/`IterNextOrUndef`/`IterClose`/`IterCloseQuiet`), also through block parameters.
/// Nothing else sees it (not stored, passed, captured, returned, compared), so it may live on the C stack of the
/// generic entry that makes it (emit_c.rs `entry`, rt/tsn2_arr.h tsn2_new_arr_stk). Not in generators / async functions
/// (their parameters live in a heap frame). Like the stack literals of mir_escape.rs, a getter on Array.prototype / Object.prototype
/// for an index past the end would see it as `this` (TSN2_VERIFY catches a store of it into the heap).
pub fn rest_local(m: &mir::Func, iter_ok: bool) -> bool {
    if !m.rest || m.nparams == 0 || m.gk != super::hir::GenKind::None {
        return false;
    }
    let mut set: rustc_hash::FxHashSet<mir::ValId> = rustc_hash::FxHashSet::default();
    for b in &m.blocks {
        for i in &b.insts {
            if matches!(i.op, Op::Param(n) if n + 1 == m.nparams) {
                set.insert(i.dst);
            }
        }
    }
    if set.is_empty() {
        return true;
    }
    // the block parameters the array flows into join the set (to a fixpoint)
    loop {
        let n = set.len();
        for b in &m.blocks {
            for (t, args) in mir::edges(b) {
                for (k, a) in args.iter().enumerate() {
                    if set.contains(a) {
                        let Some(&p) = m.blocks[t as usize].params.get(k) else { return false };
                        set.insert(p);
                    }
                }
            }
        }
        if set.len() == n {
            break;
        }
    }
    // lir_iter.rs: the first MAX GetIterator / ForInKeys in a non-resumable function live on the C stack (OOp::IterHere).
    let here: rustc_hash::FxHashSet<mir::ValId> = if iter_ok {
        m.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter(|i| matches!(i.op, Op::Prim(super::hir::Prim::GetIterator | super::hir::Prim::ForInKeys, _)))
            .take(super::lir_iter::MAX as usize)
            .map(|i| i.dst)
            .collect()
    } else {
        Default::default()
    };
    let mut it_set: rustc_hash::FxHashSet<mir::ValId> = Default::default();
    for b in &m.blocks {
        for i in &b.insts {
            match &i.op {
                Op::GetProp(_, k) if k == "length" => {}
                Op::GetElem(_, k) if !set.contains(k) => {}
                Op::Prim(super::hir::Prim::ArgsLen, _) => {}
                Op::Prim(super::hir::Prim::ArgAt | super::hir::Prim::ArgElem, xs) if xs.len() == 2 && !set.contains(&xs[1]) => {}
                Op::Prim(super::hir::Prim::ApplyArgs, xs) if xs.len() == 3 && !set.contains(&xs[0]) && !set.contains(&xs[1]) => {}
                Op::Prim(super::hir::Prim::ApplyArgsM, xs) if xs.len() == 4 && !set.contains(&xs[0]) && !set.contains(&xs[1]) && !set.contains(&xs[2]) => {}
                Op::Prim(super::hir::Prim::GetIterator, xs) if xs.len() == 1 && set.contains(&xs[0]) && here.contains(&i.dst) => {
                    it_set.insert(i.dst);
                }
                op => {
                    if super::predict::operands(op).iter().any(|x| set.contains(x)) {
                        return false;
                    }
                }
            }
        }
        if let Term::Branch(x, ..) | Term::Return(x) | Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } = &b.term
            && set.contains(x)
        {
            return false;
        }
    }
    if !it_set.is_empty() {
        loop {
            let n = it_set.len();
            for b in &m.blocks {
                for (t, args) in mir::edges(b) {
                    for (k, a) in args.iter().enumerate() {
                        if it_set.contains(a) {
                            let Some(&p) = m.blocks[t as usize].params.get(k) else { return false };
                            it_set.insert(p);
                        }
                    }
                }
            }
            if it_set.len() == n {
                break;
            }
        }
        for b in &m.blocks {
            for i in &b.insts {
                if !super::predict::operands(&i.op).iter().any(|x| it_set.contains(x)) {
                    continue;
                }
                match &i.op {
                    Op::Prim(
                        super::hir::Prim::IterStep
                            | super::hir::Prim::IterValue
                            | super::hir::Prim::IterNextOrUndef
                            | super::hir::Prim::IterSkip
                            | super::hir::Prim::IterClose
                            | super::hir::Prim::IterCloseQuiet,
                        xs,
                    ) if xs.len() == 1 && it_set.contains(&xs[0]) => {}
                    _ => return false,
                }
            }
            if let Term::Branch(x, ..) | Term::Return(x) | Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } = &b.term
                && it_set.contains(x)
            {
                return false;
            }
        }
    }
    true
}

pub fn specialize(m: &mir::Func, strs: &mut Strings, pred: &FuncPred, nothrow: &rustc_hash::FxHashSet<DeclId>) -> LFunc {
    let ptys = pred.sig.params.iter().map(|&r| rep_lty(r)).collect();
    let rty = rep_lty(pred.sig.ret);
    let mut s = Sp {
        m,
        out: LFunc {
            nsites: 0,
            ncaptures: m.ncaptures,
            id: m.id,
            name: m.name.clone(),
            nparams: m.nparams,
            blocks: Vec::new(),
            tys: Vec::new(),
            is_init: m.is_init,
            once: false,
            loop_callee: false,
            kind: m.kind,
            rest: m.rest,
            rest_local: rest_local(m, pred.rest_iter),
            inst_hint: pred.contract.as_ref().and_then(|c| c.cap).or(pred.inst_cap).unwrap_or(m.inst_hint),
            length: m.length,
            ptys,
            rty,
            locals: Vec::new(),
            shapes: Vec::new(),
            mods: Vec::new(),
            hint: pred.hint.as_ref().map(|h| (h.id, h.kinds.clone(), h.sig.params.iter().map(|&r| rep_lty(r)).collect(), rep_lty(h.sig.ret), h.auto)),
            rcon: pred.rcon.clone(),
            gk: m.gk,
            locs: m.locs.clone(),
        },
        map: vec![u32::MAX; m.tys.len()],
        cur: 0,
        strs,
        pred,
        opt: Default::default(),
        nothrow,
        asm: super::assume::hc_facts(m),
        big: super::lir_big::plan(m, pred),
    };
    super::lir_opt::start(&mut s);
    // block parameters keep their MIR representation
    for b in &m.blocks {
        let params = b.params.iter().map(|&p| s.def(p)).collect();
        s.out.blocks.push(LBlock { params, insts: Vec::new(), term: LTerm::Unreachable });
    }
    if super::lir_opt::dead_function(&mut s) {
        return s.out;
    }
    // reverse postorder: every value is specialized after its definition (SSA dominance)
    for bi in rpo(m) {
        let b = &m.blocks[bi];
        s.cur = bi;
        if bi == 0 {
            super::lir_contract::entry(&mut s);
            super::assume::this_entry(&mut s);
        }
        if !super::lir_opt::block_insts(&mut s, bi, &b.insts) {
            continue; // the solve proves the block stops before its terminator (lir_opt.rs: a trap, or nothing)
        }
        let t = match &b.term {
            Term::Jump(t, args) => LTerm::Jump(*t, args.iter().enumerate().map(|(i, &a)| s.as_param(a, *t, i)).collect()),
            Term::Branch(c, t, ta, f, fa) => {
                let c = s.map[*c as usize];
                let ta2 = ta.iter().enumerate().map(|(i, &a)| s.as_param(a, *t, i)).collect();
                let fa2 = fa.iter().enumerate().map(|(i, &a)| s.as_param(a, *f, i)).collect();
                LTerm::Branch(c, *t, ta2, *f, fa2)
            }
            Term::Return(v) => {
                let v = s.to(*v, s.out.rty);
                LTerm::Return(v)
            }
            Term::Unreachable => LTerm::Unreachable,
            Term::Throw(v, e, off) => {
                let e = s.lexc(e);
                let v = s.to(*v, LTy::V);
                LTerm::Throw(v, e, *off)
            }
            Term::Yield { val, resume } => LTerm::Yield(s.to(*val, LTy::V), *resume),
            Term::Await { val, resume } => LTerm::Await(s.to(*val, LTy::V), *resume),
        };
        s.out.blocks[bi].term = t;
    }
    super::lir_contract::finish(&mut s);
    if !s.opt.unused_pins.is_empty() {
        for v in super::emit_c::reads(&s.out) {
            s.opt.unused_pins.remove(&v);
        }
        for b in &mut s.out.blocks {
            b.insts.retain(|i| !s.opt.unused_pins.contains(&i.dst));
        }
    }
    s.out
}

fn lty(t: MTy) -> LTy {
    match t {
        MTy::F64 => LTy::F64,
        MTy::Bool => LTy::Bool,
        MTy::V => LTy::V,
        MTy::Cell => LTy::Cell,
    }
}

impl Sp<'_> {
    pub(super) fn new(&mut self, t: LTy) -> LVal {
        self.out.tys.push(t);
        (self.out.tys.len() - 1) as LVal
    }
    /// the LIR value standing for a MIR value (same representation)
    fn def(&mut self, v: mir::ValId) -> LVal {
        let l = self.new(rep_lty(self.pred.reps[v as usize]));
        self.map[v as usize] = l;
        super::lir_opt::note_mir_range(self, v, l);
        l
    }
    pub(super) fn push(&mut self, t: LTy, op: LOp) -> LVal {
        if let Some(r) = super::lir_opt::try_verified_rewrite(self, t, &op) {
            return r;
        }
        self.push_raw(t, op)
    }
    pub(super) fn push_raw(&mut self, t: LTy, op: LOp) -> LVal {
        let d = self.new(t);
        let bi = self.cur;
        let ii = self.out.blocks[bi].insts.len();
        super::lir_opt::note_push(self, d, bi, ii, &op);
        self.out.blocks[bi].insts.push(LInst { dst: d, op, exc: LExc::None, src: u32::MAX });
        d
    }
    pub(super) fn site(&mut self) -> u32 {
        self.out.nsites += 1;
        self.out.nsites - 1
    }
    /// MIR value `v` is a `Kind::Hint` point that says string (an element of a `string[]` field, hir_types.rs `elem_hint`)
    fn str_hint(&self, v: mir::ValId) -> bool {
        self.m.blocks.iter().flat_map(|b| b.insts.iter()).any(|i| i.dst == v && matches!(&i.op, Op::TypeChk(_, c) if c.kind == super::types::Kind::Hint && c.tf == super::predict::P_STR))
    }
    pub(super) fn ty_of(&self, l: LVal) -> LTy {
        self.out.tys[l as usize]
    }
    /// a MIR value in the wanted representation (inserting the conversion)
    pub(super) fn to(&mut self, v: mir::ValId, want: LTy) -> LVal {
        let l = self.map[v as usize];
        self.conv(l, want)
    }
    pub(super) fn conv(&mut self, l: LVal, want: LTy) -> LVal {
        match (self.ty_of(l), want) {
            (a, b) if a == b => l,
            (LTy::I32 | LTy::I64, _) | (_, LTy::I32 | LTy::I64) => super::lir_opt::conv(self, l, want),
            (LTy::F64, LTy::V) => self.push(LTy::V, LOp::BoxF64(l)),
            (LTy::Bool, LTy::V) => self.push(LTy::V, LOp::BoxBool(l)),
            (LTy::V, LTy::F64) => self.push(LTy::F64, LOp::ToNumV(l)),
            (LTy::Bool, LTy::F64) => self.push(LTy::F64, LOp::BoolToF64(l)),
            (LTy::V, LTy::Bool) => self.push(LTy::Bool, LOp::TruthyV(l)),
            (LTy::F64, LTy::Bool) => self.push(LTy::Bool, LOp::TruthyF64(l)),
            _ => unreachable!(),
        }
    }
    fn as_param(&mut self, a: mir::ValId, target: u32, i: usize) -> LVal {
        let want = self.ty_of(self.out.blocks[target as usize].params[i]);
        self.to(a, want)
    }

    pub(super) fn inst(&mut self, i: &mir::Inst) {
        // the exception edge's arguments are converted before the instruction (they are values from before it)
        let exc = self.lexc(&i.exc);
        let start = self.out.blocks[self.cur].insts.len();
        let prev_vals = self.out.tys.len() as LVal;
        self.inst_body(i);
        let mapped = self.map[i.dst as usize];
        if mapped != u32::MAX && mapped >= prev_vals {
            super::lir_opt::note_mir_range(self, i.dst, mapped);
        }
        // (an object literal passed to read-only parameters without escaping: marked for TSN2_VERIFY, predict.rs ro_mark)
        if self.pred.ro_mark.contains(&i.dst) && self.pred.insts.get(&i.dst) != Some(&crate::predict::IPred::SrNew) {
            let o = self.to(i.dst, LTy::V);
            self.push(LTy::V, LOp::Rt("tsn2v_ro_mark", vec![o]));
        }
        self.mark_exc(i, exc, start);
        // every instruction of the expansion names the MIR instruction's location (Error.stack: an error raised inside a
        // guarded property read is checked at a later instruction, but its frame is the read's C line)
        if i.src != u32::MAX {
            let insts = &mut self.out.blocks[self.cur].insts;
            let from = start.min(insts.len());
            for l in &mut insts[from..] {
                if l.src == u32::MAX {
                    l.src = i.src;
                }
            }
        }
    }

    fn inst_body(&mut self, i: &mir::Inst) {
        if super::lir_opt::inst(self, i) {
            return;
        }
        let mt = self.m.tys[i.dst as usize];
        let t = lty(mt);
        let op = match &i.op {
            Op::Const(c) => match c {
                Const::Num(n) => LOp::ConstF64(*n),
                Const::Bool(b) => LOp::ConstBool(*b),
                Const::Undef => LOp::ConstUndef,
                Const::Null => LOp::ConstNull,
                Const::Str(s) => LOp::ConstStr(self.strs.intern(s)),
                // BigInt constants are named like strings; `link` defines the marked ones as BigInt values
                Const::BigInt(d) => LOp::ConstStr(self.strs.intern(&format!("{}{d}", crate::emit_c::BIGINT_MARK))),
            },
            Op::Param(n) => LOp::Param(*n),
            Op::Truthy(v) => {
                let l = self.map[*v as usize];
                let r = self.conv(l, LTy::Bool);
                self.map[i.dst as usize] = r;
                return;
            }
            Op::ToNum(v) => {
                let l = self.map[*v as usize];
                let r = self.conv(l, LTy::F64);
                self.map[i.dst as usize] = r;
                return;
            }
            Op::ToStr(v) => LOp::VToStr(self.to(*v, LTy::V)),
            Op::IsNullish(v) => LOp::VIsNullish(self.to(*v, LTy::V)),
            Op::Unary(op @ (UnOp::Neg | UnOp::BitNot | UnOp::Inc | UnOp::Dec | UnOp::ToNumeric), v) if t == LTy::V => {
                let name = match op {
                    UnOp::Neg => "tsn2_neg_v",
                    UnOp::BitNot => "tsn2_bitnot_v",
                    UnOp::Inc => "tsn2_inc_v",
                    UnOp::Dec => "tsn2_dec_v",
                    _ => "tsn2_tonumeric",
                };
                LOp::Rt(name, vec![self.to(*v, LTy::V)])
            }
            Op::Unary(op @ (UnOp::Inc | UnOp::Dec | UnOp::ToNumeric), v) => {
                let x = self.num_operand(*v);
                if *op == UnOp::ToNumeric {
                    self.map[i.dst as usize] = x;
                    return;
                }
                let one = self.push(LTy::F64, LOp::ConstF64(1.0));
                LOp::F64Bin(if *op == UnOp::Inc { BinOp::Add } else { BinOp::Sub }, x, one)
            }
            Op::Unary(op, v) => match op {
                UnOp::Neg => LOp::F64Neg(self.to(*v, LTy::F64)),
                UnOp::Plus => {
                    let r = self.to(*v, LTy::F64);
                    self.map[i.dst as usize] = r;
                    return;
                }
                UnOp::BitNot => LOp::F64BitNot(self.to(*v, LTy::F64)),
                UnOp::Not => LOp::BoolNot(self.to(*v, LTy::Bool)),
                UnOp::Typeof => LOp::VTypeof(self.to(*v, LTy::V)),
                UnOp::Inc | UnOp::Dec | UnOp::ToNumeric => unreachable!(),
            },
            Op::Bin(op, a, b) if self.pred.big.contains(&i.dst) && self.ty_of(self.map[*a as usize]) == LTy::V && self.ty_of(self.map[*b as usize]) == LTy::V && t == (if super::lir_big::cmp(*op) { LTy::Bool } else { LTy::V }) => {
                // an operation on BigInts (FuncPred::big, lir_big.rs): the BigInt operator, its result in a frame buffer when
                // only another such operation reads it
                let name = super::lir_big::name(*op, self.big.temp.contains(&i.dst), self.big.unt.get(&i.dst).copied().unwrap_or(0));
                LOp::Rt(name, vec![self.to(*a, LTy::V), self.to(*b, LTy::V)])
            }
            Op::Bin(op, a, b) if super::lir_big::arith(*op) && (self.big.temp.contains(a) || self.big.temp.contains(b)) => {
                // the reader of a BigInt temporary that is not such an operation after all (an operand or the result is
                // unboxed): the temporary moves to the heap first, the generic operator may return its operand
                for x in [*a, *b] {
                    if self.big.temp.contains(&x) {
                        let l = self.to(x, LTy::V);
                        self.map[x as usize] = self.push(LTy::V, LOp::Rt("tsn2_big_heap", vec![l]));
                    }
                }
                self.bin(*op, *a, *b, t)
            }
            Op::Bin(op, a, b) => self.bin(*op, *a, *b, t),
            Op::LoadModVar(d) => LOp::LoadMod(*d),
            Op::StoreModVar(d, v) => LOp::StoreMod(*d, self.to(*v, LTy::V)),
            Op::CallDirect(d, args) => LOp::CallDirect(*d, args.iter().map(|&a| self.to(a, LTy::V)).collect()),
            Op::EvalMods(steps) => LOp::EvalMods(steps.clone()),
            Op::Builtin(Builtin::ConsoleLog, args) => LOp::ConsoleLog(args.iter().map(|&a| self.to(a, LTy::V)).collect()),
            Op::Native(name, args) => LOp::Native(name.clone(), args.iter().map(|&a| self.to(a, LTy::V)).collect()),
            Op::NewObj(keys, vals) => {
                let ks = keys.iter().map(|k| self.strs.intern(k)).collect();
                let vs = vals.iter().map(|&v| self.to(v, LTy::V)).collect();
                LOp::NewObj(self.site(), ks, vs)
            }
            // `.length` of an element of a `string[]` field (types.rs Kind::Hint): a string's length inline, else the generic read
            Op::GetProp(o, k) if k == "length" && t == LTy::V && self.str_hint(*o) => LOp::Rt("tsn2p_slen", vec![self.to(*o, LTy::V)]),
            Op::GetProp(o, k) => {
                let o = self.to(*o, LTy::V);
                LOp::GetIC(self.site(), o, self.strs.intern(k))
            }
            Op::SetProp(o, k, v) => {
                let o = self.to(*o, LTy::V);
                let v = self.to(*v, LTy::V);
                LOp::SetIC(self.site(), o, self.strs.intern(k), v)
            }
            Op::GetElem(o, k) => LOp::GetElemV(self.to(*o, LTy::V), self.to(*k, LTy::V)),
            Op::NewCell(v) => LOp::NewCell(self.to(*v, LTy::V)),
            Op::LoadCell(c) => LOp::LoadCell(self.map[*c as usize]),
            Op::StoreCell(c, v) => {
                let c = self.map[*c as usize];
                LOp::StoreCell(c, self.to(*v, LTy::V))
            }
            Op::EnvCell(i) => LOp::EnvCell(*i),
            Op::EnvVal(i) => LOp::EnvVal(*i),
            Op::MakeClosure(d, cells) => LOp::MakeClosure(*d, cells.iter().map(|&c| if self.ty_of(self.map[c as usize]) == LTy::Cell { self.map[c as usize] } else { self.to(c, LTy::V) }).collect()),   // (captured values: mir_capval.rs)
            Op::FuncObj(d) => LOp::FuncObj(*d),
            Op::CallMethod(..) | Op::CallMethodElem(..) if let Some(op) = super::lir_mload::call(self, &i.op) => op,
            Op::CallMethod(o, k, args, _) => {
                let o = self.to(*o, LTy::V);
                let args = args.iter().map(|&a| self.to(a, LTy::V)).collect();
                LOp::CallMethodIC(self.site(), o, self.strs.intern(k), args)
            }
            Op::CallMethodElem(o, k, args, _) => {
                let o = self.to(*o, LTy::V);
                let k = self.to(*k, LTy::V);
                LOp::CallMethodElem(o, k, args.iter().map(|&a| self.to(a, LTy::V)).collect())
            }
            Op::NewArr(vs) => LOp::NewArr(vs.iter().map(|&v| self.to(v, LTy::V)).collect()),
            Op::This => LOp::This,
            Op::Global(n) => LOp::GlobalIC(self.site(), self.strs.intern(n)),
            Op::RegExpLit(b, fl) => {
                if let Some(m) = crate::regex_c::mark(b, fl) {
                    self.strs.intern(&m);
                }
                LOp::RegExpLit(self.site(), self.strs.intern(b), self.strs.intern(fl), self.opt.re_shared.contains(&i.dst))
            }
            Op::Call(f, t, args) => {
                let f = self.to(*f, LTy::V);
                let t = self.to(*t, LTy::V);
                LOp::Call(f, t, args.iter().map(|&a| self.to(a, LTy::V)).collect())
            }
            Op::Construct(f, args, nt, text) => {
                if let Some(m) = crate::regex_c::mark_construct(self.m, *f, args) {
                    self.strs.intern(&m);
                }
                let f = self.to(*f, LTy::V);
                let args = args.iter().map(|&a| self.to(a, LTy::V)).collect();
                let nt = self.to(*nt, LTy::V);
                LOp::Construct(f, args, nt, self.strs.intern(text))
            }
            Op::NewTarget => LOp::NewTarget,
            // (a static method the solve took as fixed: pinned, predict.rs `cstatic`)
            Op::Class(op, args) if self.pred.pins.contains(&i.dst) => LOp::Rt(if op.rt() == "tsn2_def_method" { "tsn2_def_method_pin" } else { op.rt() }, args.iter().map(|&a| self.to(a, LTy::V)).collect()),
            Op::Class(op, args) => LOp::Rt(op.rt(), args.iter().map(|&a| self.to(a, LTy::V)).collect()),
            Op::Prim(p, args) => LOp::Rt(p.rt(), args.iter().map(|&a| self.to(a, LTy::V)).collect()),
            Op::SetElem(o, k, v) => LOp::SetElemV(self.to(*o, LTy::V), self.to(*k, LTy::V), self.to(*v, LTy::V)),
            _ => self.exc_op(&i.op),
        };
        let d = self.push(t, op);
        self.map[i.dst as usize] = d;
        super::lir_opt::after(self, i.dst);
    }

    /// An operand of a Number operation: a V operand next to a known Number must not be a BigInt.
    fn num_operand(&mut self, v: mir::ValId) -> LVal {
        let l = self.map[v as usize];
        if self.ty_of(l) == LTy::V { self.push(LTy::F64, LOp::ToNumMixV(l)) } else { self.conv(l, LTy::F64) }
    }

    fn bin(&mut self, op: BinOp, a: mir::ValId, b: mir::ValId, t: LTy) -> LOp {
        let (ta, tb) = (self.m.tys[a as usize], self.m.tys[b as usize]);
        use BinOp::*;
        match op {
            Add if t == LTy::F64 => LOp::F64Bin(Add, self.to(a, LTy::F64), self.to(b, LTy::F64)),
            Add => LOp::VAdd(self.to(a, LTy::V), self.to(b, LTy::V)),
            // both operands of unknown type: the generic operator (Number or BigInt)
            Sub | Mul | Div | Mod | Exp | BitAnd | BitOr | BitXor | Shl | Shr if t == LTy::V => {
                let name = match op {
                    Sub => "tsn2_sub_v",
                    Mul => "tsn2_mul_v",
                    Div => "tsn2_div_v",
                    Mod => "tsn2_mod_v",
                    Exp => "tsn2_exp_v",
                    BitAnd => "tsn2_band_v",
                    BitOr => "tsn2_bor_v",
                    BitXor => "tsn2_bxor_v",
                    Shl => "tsn2_shl_v",
                    _ => "tsn2_shr_v",
                };
                LOp::Rt(name, vec![self.to(a, LTy::V), self.to(b, LTy::V)])
            }
            UShr if ta == MTy::V && tb == MTy::V => LOp::Rt("tsn2_ushr_v", vec![self.to(a, LTy::V), self.to(b, LTy::V)]),
            Sub | Mul | Div | Mod | Exp | BitAnd | BitOr | BitXor | Shl | Shr | UShr => LOp::F64Bin(op, self.num_operand(a), self.num_operand(b)),
            Lt | Le | Gt | Ge if ta == MTy::F64 && tb == MTy::F64 => LOp::F64Cmp(op, self.to(a, LTy::F64), self.to(b, LTy::F64)),
            StrictEq | StrictNe | LooseEq | LooseNe if ta == MTy::F64 && tb == MTy::F64 => LOp::F64Cmp(op, self.to(a, LTy::F64), self.to(b, LTy::F64)),
            StrictEq | StrictNe | LooseEq | LooseNe if ta == MTy::Bool && tb == MTy::Bool => {
                LOp::BoolEq(matches!(op, StrictEq | LooseEq), self.to(a, LTy::Bool), self.to(b, LTy::Bool))
            }
            InstanceOf | In => LOp::VRel(op, self.to(a, LTy::V), self.to(b, LTy::V)),
            _ => LOp::VCmp(op, self.to(a, LTy::V), self.to(b, LTy::V)),
        }
    }
}

/// Blocks in reverse postorder from the entry (unreachable blocks last, in index order).
pub fn rpo(m: &mir::Func) -> Vec<usize> {
    let n = m.blocks.len();
    let mut seen = vec![false; n];
    let mut post = Vec::with_capacity(n);
    let succ = |b: usize| -> Vec<usize> { mir::edges(&m.blocks[b]).into_iter().map(|(t, _)| t as usize).collect() };
    // iterative DFS
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    seen[0] = true;
    while let Some(&mut (b, ref mut i)) = stack.last_mut() {
        let ss = succ(b);
        if *i < ss.len() {
            let nx = ss[*i];
            *i += 1;
            if !seen[nx] {
                seen[nx] = true;
                stack.push((nx, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    post.reverse();
    for b in 0..n {
        if !seen[b] {
            post.push(b);
        }
    }
    post
}
