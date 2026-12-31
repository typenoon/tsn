//! Prediction-driven LIR specialization (docs/design-v2-ir.md §4): the expansions `lir::specialize` picks when predict.rs
//! proved or speculated something about an instruction. Every expansion keeps JS semantics; guarded ones fall back to the
//! generic runtime path on a miss. Hooked into lir.rs at three points: `start` (per function), `inst` (before the generic
//! expansion; true = handled), `after` (after the generic expansion: unbox a value whose representation is narrower).
use super::hir::{BinOp, DeclId, UnOp};
use super::lir::{rep_lty, LOp, LTy, LVal, Sp};
use super::mir::{self, Op};
use super::predict::{IPred, Rep, Shape, Sig};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

/// How a LoadM reads the method
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadMK {
    Plain,
    /// the receiver is proven a string (FuncPred::str_recv): the string entry of the cache is checked inline
    Str,
    /// a class-tested native's call follows (IPred::StrMaybe / DateMaybe; code runs in between): TSN2_HOLE when the receiver
    /// passes the test (lir_opt.rs native_test), whose method is the pinned built-in; the cache's load otherwise
    Test(&'static str),
    /// a named [[Get]] whose value is probably a prototype's (IPred::ProtoICP): the cache's prototype entry tested inline
    /// (tsn2p_getmp), no string entry
    Proto,
    GetterField(DeclId, u32),
}

/// Specialized LIR operations.
#[derive(Clone, Debug)]
pub enum OOp {
    ConstI32(i32),
    /// A frame slot of two tagged words, private to this function. New and
    /// Add produce unused undefined values. Has produces the tagged result.
    SmallSetNew(u32),
    SmallSetHas(u32, LVal),
    SmallSetAdd(u32, LVal),
    /// a V proven to hold this representation's kind of value (number / boolean): no check (TSN2_VERIFY checks)
    Unbox(LTy, LVal),
    /// representation change between numbers and booleans (exact by the range proof)
    Conv(LTy, LTy, LVal),
    /// integer arithmetic in I64 (operands I64, no overflow by the range proof): Add Sub Mul Mod
    IntBin(BinOp, LVal, LVal),
    /// 32-bit bit operations on I32 operands (result I32; UShr: I64)
    BitBin(BinOp, LVal, LVal),
    /// ToInt32 of a value of this type
    ToI32(LTy, LVal),
    IntNeg(LVal),
    /// comparison of two I64
    IntCmp(BinOp, LVal, LVal),
    /// inline slot of an object proven to have this shape
    LoadSlot(LVal, u32, Shape),
    StoreSlot(LVal, u32, Shape, LVal),
    /// guard chain over the shapes (slot per shape), inline cache of site n on a miss
    GetGuard(u32, LVal, u32, Vec<(Shape, u32)>),
    SetGuard(u32, LVal, u32, Vec<(Shape, u32)>, LVal),
    /// array proven: length (I64), element by integer index (I64; out of range → generic path)
    ArrLen(LVal),
    /// IPred::TaLen: the element length of a proven typed array with intact `%TypedArray%.prototype.length`
    TaLen(LVal),
    /// IPred::StrLen: the length of a proven string (a rope's too)
    StrLen(LVal),
    /// (bool: the receiver may also be undefined / null, IPred::ArrMaybe: checked)
    ArrGet(LVal, LVal, bool),
    ArrSet(LVal, LVal, LVal, bool),
    /// the same with a F64 key not proven an integer (an index takes the integer path, other numbers the generic one)
    /// (bool: the receiver may also be undefined / null, IPred::ArrMaybe: checked)
    ArrGetD(LVal, LVal, bool),
    /// ArrGetD of a site's one array of constants (arr_shared_plan): an index below the length is the element (a fast loop
    /// reads it as ArrGetD's); any other key reads a fresh copy (tsn2p_shr_getd)
    ArrGetShr(LVal, LVal),
    ArrSetD(LVal, LVal, LVal, bool),
    /// ArrGetD / ArrSetD by a tagged key (a number or anything else, e.g. number | undefined): a number takes the double-key
    /// path, anything else the generic [[Get]] / [[Set]] (the bool: the receiver is checked, IPred::ArrMaybe)
    ArrGetV(LVal, LVal, bool),
    ArrSetV(LVal, LVal, LVal, bool),
    /// ToNumber of ArrGetD's element (F64) where every use of the element is a NumPrim operand (State::num_only): the
    /// elements kind is tested once (I32 / DP: the number itself, no tagged value), anything else as ToNumber(ArrGetD)
    ArrGetDN(LVal, LVal, bool),
    /// ArrGetDN by an integer index (I64) on a proven array (IPred::Arr)
    /// (the bool: the receiver may be undefined / null, IPred::ArrMaybe: checked, else the generic path)
    ArrGetIN(LVal, LVal, bool),
    /// Array.prototype.push of one value on a proven array: the new length
    ArrPush(LVal, LVal),
    /// elements kinds: the same on arrays proven to store doubles (stored values are F64)
    ArrGetF(LVal, LVal),
    /// ArrGetF whose every use is a number operation (State::num_only): the double itself
    ArrGetFN(LVal, LVal),
    ArrSetF(LVal, LVal, LVal),
    ArrPushF(LVal, LVal),
    /// IPred::Ta: element I64 of a probable typed array of element kind `.2`; `.3`: 0 the value (V); 1 every use is a number
    /// operation (State::num_only), the result is its number (F64); 2 (IPred::TaI32) every use is a bitwise operand, the
    /// result is its ToInt32 (I32); 3 (IPred::TaW) an integer kind's element as I64, TSN2P_W past the end.
    /// TaSet value is F64, or I64 for integer kinds (ek <= 6).
    TaGet(LVal, LVal, u32, u8),
    TaSet(LVal, LVal, LVal, u32),
    /// IPred::DvGet: `o.get<T>(off[, le])` on a probable plain DataView (`tsn2_isdv0`); `ek` in 0..=8.
    /// `le`: Some(0)=omitted(BE,1 arg), Some(1)=false(BE,2 args), Some(2)=true(LE,2 args), Some(3)=undefined(BE,2 args), None=dynamic `le_val` (2 args).
    DvGet { site: u32, o: LVal, off: LVal, off_ty: LTy, ek: u32, le: Option<u8>, le_val: Option<LVal>, key: u32, ret: LTy },
    /// an array literal allocated with double elements (F64 values)
    NewArrF(Vec<LVal>),
    /// an array literal on the C stack (src/mir_escape.rs): buffer `sk<n>`, inline element capacity `cap` (rt/tsn2_stk.h)
    NewArrStk(Vec<LVal>, u32, u32),
    /// A synchronous getter in a C frame (lir_getter.rs): function, capture, buffer id.
    GetterStk(DeclId, LVal, u32),
    /// IPred::NewLit: an object of the shape's class (tsn2_alloc_obj), value i stored in slot slots[i] (literal order: a
    /// repeated key's later value wins) inside the same C expression, so nothing that may allocate or call runs between the
    /// allocation and the last slot store (tsn2_gc.h's contract for LIR allocation: no barrier on those stores).
    /// `.3`: on the C stack (src/mir_escape.rs, TSN_V2_OPT=stack), in the function's buffer `sk<n>` (rt/tsn2_stk.h)
    NewLit(Shape, Vec<u32>, Vec<LVal>, Option<u32>, bool),
    /// a literal of constants built from a table (lir_lit.rs)
    LitTree(Box<super::lir_lit::Tree>),
    /// IPred::NewInst: `new ctor(args)` of a base class: the instance allocated with the init-prefix keys (interned names)
    /// in place (hidden class cached in the site's `lit` slot, tsn2p_new_inst), then the constructor's direct entry `d` on
    /// it (env from ctor, new.target = ctor); the result is the instance
    /// `kinds`: the slot kind of each key (rt/tsn2_kind.h; empty: none): the instances get the kinded class
    /// `stk`: on the C stack (src/mir_escape.rs) in buffer `sk<n>` of `cap` slots when the class's instances fit (else the heap)
    /// `guard` (IPred::NewInstG): tsn2p_new_inst_g, the cached class serves only while the prototype chain is the one tested
    NewInst { d: DeclId, site: u32, ctor: LVal, keys: Vec<u32>, args: Vec<LVal>, ret: LTy, text: u32, kinds: Vec<u8>, stk: Option<(u32, u32)>, guard: bool },
    /// IPred::InstSlot: slot `slot` when the object's hidden class is constructor `d`'s instance class (`hci_` global,
    /// set by NewInst), else the generic [[Get]] (IC site) / [[Set]] / DefineField (key value `kv`) of key `k`
    /// (k == u32::MAX: a private name)
    /// `proven` (proof rule (a), predict_class.rs `inst_layout_proven`): the object is such an instance and the slot holds the
    /// key: no test, no generic path (TSN2_VERIFY checks the key at the slot)
    /// `kind` (TSN2_SK_*, rt/tsn2_kind.h): the slot's kind in d's kinded instance class — behind the test of that class
    /// a [[Get]] needs no check of the value, a [[Set]] / DefineField tests it (another kind: the object leaves the class)
    InstGet { site: u32, o: LVal, k: u32, d: DeclId, slot: u32, proven: bool, kind: u8 },
    /// [[Get]] of a named key through the prototype-chain IC `pic<site>` (rt/tsn2_opt.h tsn2p_getm): the method load
    /// of a call whose target is proven, and IPred::ProtoIC
    GetM(u32, LVal, u32),
    /// `v === x` (`.0`) / `v !== x` with v tagged and x a double: true exactly when v is a number equal to x (IEEE: NaN never,
    /// -0 and +0 equal), which is what tsn2_stricteq does for one number operand; never throws
    StrictEqNum(bool, LVal, LVal),
    /// `typeof v === "…"` (`.0`) / `!==`: the C test of the value (lir_typeof.rs); never throws
    TypeofIs(bool, &'static str, LVal),
    /// a new iteration record in the frame's place `.0` (lir_iter.rs), made by the C function `.1`
    IterHere(u32, &'static str, LVal),
    /// IterHere of `o.keys()` / `values()` / `entries()` (`.2`) of the value `.1`, the call folded in: a Map / Set Iterator in
    /// the frame's buffer KV_[.0] when it is a built-in one (lir_iter.rs; rt/tsn2_coll.h tsn2_get_iterator_kv_at)
    IterHereKV(u32, LVal, &'static str),
    /// the concatenation of these strings (or primitives; of two: of anything) as strings (lir_cat.rs)
    Cat(Vec<LVal>),
    /// an operand of a later Cat: a string or number as it is, anything else ToString(ToPrimitive(v)) (`.0`, of a template: ToString(v))
    CatPart(bool, LVal),
    /// `o.#x`, `o.#x = v` (the private name a value) through the cache `pic<site>` (rt/tsn2_priv.h)
    PrivGet(u32, LVal, LVal),
    PrivSet(u32, LVal, LVal, LVal),
    /// method call `o.k(args)` (generic [[Call]]) through the prototype-chain IC `pic<site>` (tsn2p_callm): IPred::ProtoIC
    CallM(u32, LVal, u32, Vec<LVal>),
    /// As CallM, but only the proven reader may see the frame-local source.
    BorrowSet(u32, LVal, u32, DeclId, LVal, LVal),
    /// CallM whose method is probably the function `.3` (IPred::ProtoDirect): its direct entry is called with the arguments
    /// `.4` (one per parameter, in its signature's representations; its result boxed from `.6`) when the method loaded is it,
    /// else the method is called with the arguments `.5` (all of them, V)
    CallMD(u32, LVal, u32, DeclId, Vec<LVal>, Vec<LVal>, LTy),
    /// the method of `o.k(args)` through the same cache, out of line; CallM / CallMD of a method loaded before the arguments (`.0`)
    /// `.3`: the receiver is proven a string (FuncPred::str_recv): the string entry of the cache is checked inline
    LoadM(u32, LVal, u32, LoadMK),
    CallMF(LVal, LVal, u32, Vec<LVal>),
    CallMDF(LVal, LVal, u32, DeclId, Vec<LVal>, Vec<LVal>, LTy),
    InstSet { site: u32, o: LVal, k: u32, d: DeclId, slot: u32, v: LVal, proven: bool, kind: u8 },
    InstDef { o: LVal, kv: LVal, k: u32, d: DeclId, slot: u32, v: LVal, named: bool, proven: bool, kind: u8 },
    /// proof rule (b): the method load of `o.k(...)` elided for direct target `d`; under TSN2_VERIFY the load runs and must give
    /// d's function (a statement; nothing otherwise)
    MethodChk(LVal, u32, DeclId),
    /// the method load of `o.k(...)` with a direct target `d` proven for every object receiver, `o` maybe undefined / null:
    /// throws as the load would for those (a statement); under TSN2_VERIFY the load runs and must give d's function
    MethodChkN(LVal, u32, DeclId),
    /// code the solve proves never runs (predict_reach.rs): a loud abort naming the place (`.1` false), or under
    /// TSN_V2_CHECK_PROOFS a report that the original code continues after (`.1` true)
    Trap(String, bool),
    /// `Op::TypeChk` of a debug build (src/types.rs): a statement
    TyDebug(LVal, Box<super::types::TChk>),
    /// `Op::TypeChk`: the value in this representation (V, F64, Bool), or a pending TypeError; its exception edge is taken
    /// by the check itself (emit_c.rs)
    TyChk(LTy, LVal, u8),
    /// direct call of a function's direct entry: env from this function object (None: no environment), this (None: undefined)
    Call { d: DeclId, env: Option<LVal>, this: Option<LVal>, args: Vec<LVal> },
    /// IPred::DirectMaybe: direct call of `d` with function object `f` when that is an object; else [[Call]] of `f` (throws)
    CallMaybe { d: DeclId, f: LVal, this: Option<LVal>, args: Vec<LVal>, ret: LTy },
    /// IPred::DirectGuard: `d`'s direct entry with `args` (its signature's representations, result boxed from `ret`) when the
    /// callee `f` is a closure of `d`, else the generic call with `va` (all V)
    CallG { d: DeclId, f: LVal, this: LVal, args: Vec<LVal>, va: Vec<LVal>, ret: LTy },
    /// scalar-replaced field: initialize / read / write local n
    LocalSet(u32, LVal),
    LocalGet(u32),
    /// ToNumber of a value proven a primitive that is not a string, symbol or BigInt (IPred::NumPrim): never throws
    ToNumPrim(LVal),
    /// IPred::StrCharCode: the code unit of a proven string at a number index (NaN out of range); flattens a rope
    StrCharCode(LVal, LVal),
    /// IPred::StrNative: String.prototype's native C function on a proven string (TSN2_PSTRN checks it under TSN2_VERIFY)
    CallNative(&'static str, LVal, Vec<LVal>),
    /// IPred::StrMaybe / DateMaybe: `o.k(args)` as the native `.1` when o is a string / a plain Date, else as CallM through IC `pic<.0>`
    CallNativeS(u32, &'static str, LVal, u32, Vec<LVal>),
    /// startsWith(x + y). A (site, key) keeps CallNativeS dispatch and a boxed
    /// result. None is the typed StrFn on a proven string, returning Bool.
    StartsWithCat(Option<(u32, u32)>, LVal, [LVal; 2]),
    /// CallNativeSM with a two-part prefix, preserving the method loaded before the arguments.
    StartsWithCatM(LVal, LVal, u32, [LVal; 2]),
    /// the same, the method loaded before the arguments by a LoadM with LoadMK::Test (`.1`): TSN2_HOLE when the receiver
    /// passed the class test there (the native `.0`), else the method to call (`.2` the receiver, `.3` the key)
    CallNativeSM(&'static str, LVal, LVal, u32, Vec<LVal>),
    /// IPred::StrNative with number arguments known unboxed (str_typed): the typed C function of rt/tsn2_strfn.h, its
    /// result type, the proven string, its arguments with their types (F64: ToIntegerOrInfinity'd, clamped to int64)
    StrFn(&'static str, LTy, LVal, Vec<(LTy, LVal)>),
    /// IPred::MathFn: a libm function of a double (Math.abs / floor / ceil / trunc / sqrt)
    MathFn(&'static str, LVal),
    /// the same with two arguments (Math.min / max / imul)
    MathFn2(&'static str, LVal, LVal),
    /// IPred::ArrIter: Array.prototype.forEach / map / filter / reduce (kind 0..3) of a proven array, the callback's direct
    /// entry called in the loop (its parameter / result representations; reduce: the initial value)
    ArrIter { kind: u8, d: DeclId, arr: LVal, cb: LVal, init: Option<LVal>, ptys: Vec<LTy>, ret: LTy },
    /// measurements only (acccount.rs): C text with operands `$n`; the bool: cannot throw
    Raw(String, Vec<LVal>, bool),
}

// ---------------------------------------------------------------------------------------------------------------------
// code the solve proves never runs (predict_reach.rs; FuncPred traps / dead_blocks / dead_fn)

/// The place of instruction `j` of block `bi` (`insts.len()`: its terminator) for the trap's message: `file:line`.
fn trap_place(s: &Sp, bi: usize, j: usize) -> String {
    let b = &s.m.blocks[bi];
    let src = b.insts.get(j).map(|i| i.src).or_else(|| b.insts.iter().rev().map(|i| i.src).find(|&o| o != u32::MAX)).unwrap_or(u32::MAX);
    match s.m.locs.iter().find(|l| l.off == src) {
        Some(l) => format!("{}:{}", l.url, l.line),
        None => match s.m.locs.first() {
            Some(l) => format!("{}:{} (function {})", l.url, l.line, s.m.name),
            None => format!("function {}", s.m.name),
        },
    }
}

/// The whole function never runs: its body is one trap (TSN_V2_CHECK_PROOFS: a report at its entry, the body kept).
pub(super) fn dead_function(s: &mut Sp) -> bool {
    if !s.pred.dead_fn {
        return false;
    }
    let at = format!("{} (never called)", trap_place(s, 0, 0));
    if s.pred.check {
        return false; // check_reach reports at the entry
    }
    s.cur = 0;
    push(s, LTy::V, OOp::Trap(at, false));
    true
}

/// The instructions of block `bi`, up to where the solve proves it stops running (`cut`: a trap there, the rest dropped;
/// a block never entered: nothing). True: the block reaches its terminator, which the caller emits.
pub(super) fn block_insts(s: &mut Sp, bi: usize, insts: &[mir::Inst]) -> bool {
    let cut = cut(s, bi);
    if cut == Some(usize::MAX) {
        return false;
    }
    let mut j = 0;
    while j < insts.len() {
        let i = &insts[j];
        if cut == Some(j) {
            trap(s, bi, j);
            return false;
        }
        check_reach(s, bi, j);
        if matches!(i.op, Op::NewArr(_)) && s.opt.pick.contains_key(&i.dst) {
            j += 1;
            continue;
        }
        if let Some(end) = init_run(s, insts, j, cut) {
            j = end;
            continue;
        }
        j += 1;
        if super::lir_lit::lower(s, i) {
            continue;
        }
        s.inst(i);
    }
    if cut.is_some() {
        trap(s, bi, insts.len());
        return false;
    }
    check_reach(s, bi, insts.len());
    true
}

/// TSN_V2_LITPICK=0: no `lit_pick_plan` (the array literal is made and read).
pub(crate) fn lit_pick_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("TSN_V2_LITPICK").is_ok_and(|v| v == "0") && !super::acccount::on() && !super::esccount::on())
}

/// Array literals `[x0, ..., xn-1]` (n <= 16, no holes or spreads: MIR NewArr) whose only use is the receiver of one element
/// read `[..][k]` later in the same block (colord's hsvaToRgba: `[v, c, b, b, d, v][module]`). Nothing else can see the array:
/// it is not stored, passed, compared or captured, and the read is the last time it exists. The read of an index below n
/// is that element; any other key (out of range, not an index, a string) makes the array then and reads it, as the program
/// would (a getter of Array.prototype / Object.prototype sees an array with the same elements). Not a literal of a constant
/// tree (lir_lit.rs: built from a table, its inner literals emit nothing).
fn lit_pick_plan(m: &mir::Func, pred: &crate::predict::FuncPred, uses: &FxHashMap<mir::ValId, (u32, u32)>, lits: &super::lir_lit::Plan) -> FxHashMap<mir::ValId, Vec<mir::ValId>> {
    let mut out = FxHashMap::default();
    if !lit_pick_on() || pred.check {
        return out;
    }
    for b in &m.blocks {
        for (j, i) in b.insts.iter().enumerate() {
            let Op::NewArr(xs) = &i.op else { continue };
            if xs.is_empty() || xs.len() > 16 || !matches!(i.exc, mir::Exc::None) || pred.stack.contains_key(&i.dst) || matches!(pred.insts.get(&i.dst), Some(IPred::TempNew(..))) || lits.takes(i.dst) || uses.get(&i.dst).map(|u| u.0) != Some(1) {
                continue;
            }
            if b.insts[j + 1..].iter().any(|r| matches!(&r.op, Op::GetElem(o, k) if *o == i.dst && *k != i.dst)) {
                out.insert(i.dst, xs.clone());
            }
        }
    }
    out
}

/// TSN_V2_ARRSHR=0: no arr_shared_plan.
fn arr_shared_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("TSN_V2_ARRSHR").is_ok_and(|v| v == "0") && !super::acccount::on() && !super::esccount::on())
}

/// Array literals of 1..=16 constants (numbers, strings, booleans, undefined, null) that no code can see as an object:
/// the literal and the block parameters it flows into (every value a parameter receives is such a holder) are only read
/// by `h[k]` (not as the key), `h.length` and as a condition. One array per site then serves every evaluation (made at
/// the first, kept in a static the collector scans, as v1's constant arrays): nothing can store into it, and an element
/// read is an own data property below the length. A read of any other key (not an index, out of range: a getter of
/// Array.prototype / Object.prototype could see the receiver) reads a fresh copy, as the program would
/// (tsn2p_shr_get, rt/tsn2_opt.h). noble-hashes' MD5 `s = [7, 12, 17, 22]` per round: no allocation per round.
fn arr_shared_plan(m: &mir::Func, pred: &crate::predict::FuncPred, lits: &super::lir_lit::Plan, pick: &FxHashMap<mir::ValId, Vec<mir::ValId>>) -> (FxHashMap<mir::ValId, bool>, FxHashSet<mir::ValId>) {
    let mut out: FxHashMap<mir::ValId, bool> = FxHashMap::default();
    if !arr_shared_on() || pred.check {
        return (out, FxHashSet::default());
    }
    let mut consts: FxHashSet<mir::ValId> = FxHashSet::default();
    for b in &m.blocks {
        for i in &b.insts {
            if matches!(&i.op, Op::Const(mir::Const::Num(_) | mir::Const::Str(_) | mir::Const::Bool(_) | mir::Const::Undef | mir::Const::Null)) {
                consts.insert(i.dst);
            }
        }
    }
    // (only a literal a loop evaluates: elsewhere one evaluation saves nothing and the static costs code — pi's .text)
    let depth = crate::predict::loop_depth(m);
    for (bi, b) in m.blocks.iter().enumerate() {
        if depth[bi] == 0 {
            continue;
        }
        for i in &b.insts {
            let Op::NewArr(xs) = &i.op else { continue };
            let f64 = match pred.insts.get(&i.dst) {
                None => false,
                Some(IPred::NewArrF64) => true,
                _ => continue,
            };
            if xs.is_empty() || xs.len() > 16 || !matches!(i.exc, mir::Exc::None) || pred.stack.contains_key(&i.dst) || lits.takes(i.dst) || pick.contains_key(&i.dst) || !xs.iter().all(|x| consts.contains(x)) {
                continue;
            }
            out.insert(i.dst, f64);
        }
    }
    if out.is_empty() {
        return (out, FxHashSet::default());
    }
    // the holders: the literals, and block parameters any of them flows into (to a fixpoint)
    let mut hold: FxHashSet<mir::ValId> = out.keys().copied().collect();
    loop {
        let n = hold.len();
        for b in &m.blocks {
            for (t, args) in mir::edges(b) {
                let ps = &m.blocks[t as usize].params;
                for (k, a) in args.iter().enumerate() {
                    if hold.contains(a) && k < ps.len() {
                        hold.insert(ps[k]);
                    }
                }
            }
        }
        if hold.len() == n {
            break;
        }
    }
    // a holder that fails a rule drops out with every holder it shares a parameter with (union by edges)
    let mut bad: FxHashSet<mir::ValId> = FxHashSet::default();
    let mut link: Vec<(mir::ValId, mir::ValId)> = Vec::new();
    for b in &m.blocks {
        for &p in &b.params {
            if hold.contains(&p) && matches!(pred.insts.get(&p), Some(IPred::SrNew)) {
                bad.insert(p);
            }
        }
        for (t, args) in mir::edges(b) {
            let ps = &m.blocks[t as usize].params;
            for (k, a) in args.iter().enumerate() {
                let Some(&p) = ps.get(k) else {
                    if hold.contains(a) {
                        bad.insert(*a);
                    }
                    continue;
                };
                match (hold.contains(a), hold.contains(&p)) {
                    (true, true) => link.push((*a, p)),
                    (false, true) => {
                        bad.insert(p);
                    }
                    _ => {}
                }
            }
        }
        for i in &b.insts {
            let ok = match &i.op {
                Op::GetElem(_, k) => !hold.contains(k),
                Op::GetProp(_, k) => k == "length",
                Op::Truthy(_) => true,
                _ => false,
            };
            for x in crate::predict::operands(&i.op) {
                if hold.contains(&x) && !ok {
                    bad.insert(x);
                }
            }
            if let Op::GetElem(_, k) = &i.op
                && hold.contains(k)
            {
                bad.insert(*k);
            }
        }
        let tv: Vec<mir::ValId> = match &b.term {
            mir::Term::Branch(c, ..) => vec![*c],
            mir::Term::Return(v) | mir::Term::Throw(v, ..) | mir::Term::Yield { val: v, .. } | mir::Term::Await { val: v, .. } => vec![*v],
            _ => vec![],
        };
        for v in tv {
            if hold.contains(&v) {
                bad.insert(v);
            }
        }
    }
    loop {
        let n = bad.len();
        for &(a, p) in &link {
            if bad.contains(&a) || bad.contains(&p) {
                bad.insert(a);
                bad.insert(p);
            }
        }
        if bad.len() == n {
            break;
        }
    }
    out.retain(|v, _| !bad.contains(v));
    hold.retain(|v| !bad.contains(v));
    (out, hold)
}

/// TSN_V2_INITRUN=0: no `init_run` (one runtime call per field definition, as before).
pub(crate) fn init_run_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("TSN_V2_INITRUN").is_ok_and(|v| v == "0") && !super::acccount::on() && !super::esccount::on())
}

/// A constructor's run of field definitions starting at instruction `j`: two or more DefineField / PrivAdd on `this` with
/// no prediction of their own (the generic `tsn2_def_field` / `tsn2_priv_add_*` calls), between them only instructions
/// that cannot look at the object or fail: constants, `this`, captured variables, fresh arrays / literals / closures. Those are
/// lowered first, in their order; the definitions become one `tsn2p_init_run(this, mask, k0, v0, k1, v1, ...)`
/// (rt/tsn2_priv.h: the site remembers the class the run leads to), which adds the keys in the same order and stops at
/// the first that throws. The result: the index after the run's last definition.
fn init_run(s: &mut Sp, insts: &[mir::Inst], j: usize, cut: Option<usize>) -> Option<usize> {
    use mir::ClassOp;
    let is_def = |i: &mir::Inst| matches!(&i.op, Op::Class(ClassOp::DefineField | ClassOp::PrivAdd { .. }, xs) if xs.len() == 3);
    if !is_def(&insts[j]) || !init_run_on() || s.pred.check {
        return None;
    }
    let this_def = |v: mir::ValId| insts.iter().any(|x| x.dst == v && matches!(x.op, Op::This));
    let mut dsts: Vec<mir::ValId> = Vec::new();
    let mut defs: Vec<usize> = Vec::new();
    for (k, i) in insts.iter().enumerate().skip(j) {
        if cut == Some(k) || defs.len() == 32 {
            break;
        }
        match &i.op {
            Op::Class(ClassOp::DefineField | ClassOp::PrivAdd { .. }, xs) if xs.len() == 3 => {
                if !this_def(xs[0]) || s.pred.insts.contains_key(&i.dst) || s.pred.pins.contains(&i.dst) || s.pred.ro_mark.contains(&i.dst) || !matches!(i.exc, mir::Exc::Ret) || dsts.contains(&xs[1]) || dsts.contains(&xs[2]) {
                    break;
                }
                dsts.push(i.dst);
                defs.push(k);
            }
            Op::This | Op::Const(_) | Op::LoadCell(_) | Op::EnvCell(_) | Op::EnvVal(_) | Op::NewArr(_) | Op::MakeClosure(..) | Op::FuncObj(_) | Op::NewObj(..)
                if matches!(i.exc, mir::Exc::None) && !crate::predict::operands(&i.op).iter().any(|x| dsts.contains(x)) => {}
            _ => break,
        }
    }
    if defs.len() < 2 {
        return None;
    }
    let end = defs[defs.len() - 1] + 1;
    for (k, i) in insts.iter().enumerate().take(end).skip(j) {
        if defs.contains(&k) {
            continue;
        }
        if !super::lir_lit::lower(s, i) {
            s.inst(i);
        }
    }
    let start = s.out.blocks[s.cur].insts.len();
    let mut mask = 0u64;
    let Op::Class(_, xs0) = &insts[defs[0]].op else { unreachable!() };
    let o = s.to(xs0[0], LTy::V);
    let mut kv = Vec::new();
    for (n, &k) in defs.iter().enumerate() {
        let Op::Class(op, xs) = &insts[k].op else { unreachable!() };
        if matches!(op, ClassOp::PrivAdd { method: true, .. }) {
            mask |= 1 << n;
        }
        kv.push(s.to(xs[1], LTy::V));
        kv.push(s.to(xs[2], LTy::V));
    }
    let m = s.push(LTy::F64, LOp::ConstF64(mask as f64));
    let m = s.conv(m, LTy::V);
    let mut args = vec![o, m];
    args.extend(kv);
    let d = s.push(LTy::V, LOp::Rt("tsn2p_init_run", args));
    let src = insts[defs[0]].src;
    let li = &mut s.out.blocks[s.cur].insts;
    for l in &mut li[start..] {
        if l.src == u32::MAX {
            l.src = src;
        }
    }
    let last = li.last_mut().unwrap();
    last.exc = super::lir::LExc::Ret;
    last.src = src;
    for &k in &defs {
        s.map[insts[k].dst as usize] = d;
    }
    Some(end)
}

/// Where block `bi` stops running: Some(first instruction that never runs), Some(usize::MAX) for a block never entered
/// (nothing emitted), None (runs to its end, or TSN_V2_CHECK_PROOFS: the code is kept and `check_reach` reports).
fn cut(s: &Sp, bi: usize) -> Option<usize> {
    if s.pred.check {
        return None;
    }
    if s.pred.dead_blocks.contains(&(bi as u32)) {
        return Some(usize::MAX);
    }
    s.pred.traps.get(&(bi as u32)).map(|&c| c as usize)
}

/// The trap at instruction `c` of block `bi`; the block ends there.
fn trap(s: &mut Sp, bi: usize, c: usize) {
    let at = trap_place(s, bi, c);
    push(s, LTy::V, OOp::Trap(at, false));
    s.out.blocks[bi].term = super::lir::LTerm::Unreachable;
}

/// TSN_V2_CHECK_PROOFS: before instruction `j` of block `bi`, a report when the solve proves it never runs.
fn check_reach(s: &mut Sp, bi: usize, j: usize) {
    if !s.pred.check {
        return;
    }
    let p = s.pred;
    let hit = (j == 0 && (p.dead_blocks.contains(&(bi as u32)) || (bi == 0 && p.dead_fn))) || p.traps.get(&(bi as u32)) == Some(&(j as u32));
    if hit {
        let at = trap_place(s, bi, j);
        push(s, LTy::V, OOp::Trap(at, true));
    }
}

/// Per-function specialization state.
#[derive(Default)]
pub struct State {
    /// scalar-replaced object (MIR value) → its first local
    sr_base: FxHashMap<mir::ValId, u32>,
    /// module variables kept in locals of the module init (FuncPred::local_mods): local index (never read before a store
    /// of the same entry, predict.rs: no initialization, so the local's live range starts at its first store)
    mod_local: BTreeMap<DeclId, u32>,
    /// MIR values whose every use is an operand of a Bin predicted NumPrim (read only through ToNumPrim)
    num_only: FxHashSet<mir::ValId>,
    /// literals of constants (lir_lit.rs)
    pub(super) lits: super::lir_lit::Plan,
    /// method loads that emit nothing (lir_mload.rs)
    pub(super) mload: FxHashSet<mir::ValId>,
    /// Pinned global loads a specialized call no longer reads. Other uses may still need the receiver.
    pub(super) unused_pins: FxHashSet<LVal>,
    /// `Object.keys(x)` (GNative) whose one use is its `.length`: the count of the keys, no array (tsn2_keys_count); the
    /// length read's MIR value → the count's LIR value once lowered
    keys_len: FxHashSet<mir::ValId>,
    keys_n: FxHashMap<mir::ValId, LVal>,
    /// regular expression literals that are one object per site (re_shared)
    pub(super) re_shared: FxHashSet<mir::ValId>,
    /// exec / match calls that make no result array where their predicted pattern holds (re_pred.rs caps_plan): the
    /// indices read; the LIR value of each capture read (call, index), made right behind the call
    rx_caps: FxHashMap<mir::ValId, Vec<u32>>,
    rx_cap_vals: FxHashMap<(mir::ValId, u32), LVal>,
    /// `[x0, ..., xn-1][k]` whose array literal nothing else sees (lit_pick_plan): the array → its elements; the literal
    /// emits nothing, the read picks the element (tsn2p_lit_pick, rt/tsn2_opt.h)
    pick: FxHashMap<mir::ValId, Vec<mir::ValId>>,
    /// array literals of constants that are one array per site, and the values that hold one (arr_shared_plan): the
    /// literals → whether made as a double array (IPred::NewArrF64); the holders (literals and block parameters)
    shr: FxHashMap<mir::ValId, bool>,
    shr_hold: FxHashSet<mir::ValId>,
    /// LVal → defining (block_idx, inst_idx) for O(1) lookup in Z3-verified rewrites (lir_opt_verified.rs)
    lval_def: Vec<Option<(usize, usize)>>,
    /// LVal → proven sound integer range (or Range::ANY) for Z3-verified preconditions
    lval_range: Vec<super::predict::Range>,
}

/// String.prototype natives whose regular expression argument the runtime only reads (no @@replace / exec lookup, no
/// species constructor, nothing keeps it), with the name the non-string branch of CallNativeS is emitted under
/// (`+u`: the shared literal is replaced by a fresh object there, tsn2_re_unshare)
const RE_SHARED_NATIVES: [(&str, &str); 4] = [
    ("tsn2_strp_replace", "tsn2_strp_replace+u"),
    ("tsn2_strp_replaceall", "tsn2_strp_replaceall+u"),
    ("tsn2_strp_match", "tsn2_strp_match+u"),
    ("tsn2_strp_search", "tsn2_strp_search+u"),
];

/// Regular expression literals (not sticky) whose only use is the pattern argument of a String.prototype native the
/// runtime calls directly (StrNative / StrMaybe of RE_SHARED_NATIVES): no code can see the object, so one per site serves
/// every evaluation, its lastIndex set to 0 each time (tsn2_regexp_lit1) — the allocation and the first touches of a new
/// object per call are gone (minimatch's `s.replace(/…/g, "$1")` chains).
fn re_shared(m: &mir::Func, pred: &super::predict::FuncPred, dropped: &FxHashSet<mir::ValId>) -> FxHashSet<mir::ValId> {
    use std::cell::RefCell;
    let mut lits: FxHashSet<mir::ValId> = FxHashSet::default();
    let mut ok: FxHashSet<mir::ValId> = FxHashSet::default();
    for b in &m.blocks {
        for i in &b.insts {
            if let Op::RegExpLit(_, fl) = &i.op
                && !fl.contains('y')
            {
                lits.insert(i.dst);
            }
        }
    }
    if lits.is_empty() {
        return FxHashSet::default();
    }
    let uses: RefCell<FxHashMap<mir::ValId, u32>> = RefCell::new(FxHashMap::default());
    let count = |v: mir::ValId| {
        if lits.contains(&v) {
            *uses.borrow_mut().entry(v).or_insert(0) += 1;
        }
        v
    };
    for b in &m.blocks {
        for i in &b.insts {
            let _ = super::inline::map_op(&i.op, &count);
            if let mir::Exc::To(_, a) = &i.exc {
                a.iter().for_each(|&x| {
                    count(x);
                });
            }
            if let Op::CallMethod(o, k, args, mv) = &i.op
                && let Some(&a0) = args.first()
                && lits.contains(&a0)
                && *o != a0
                && mv.is_none_or(|x| x != a0)
                && !args[1..].contains(&a0)
                && matches!(k.as_str(), "replace" | "replaceAll" | "match" | "search")
                && let Some(IPred::StrNative(f) | IPred::StrMaybe(f)) = pred.insts.get(&i.dst)
                // Only CallNativeS unshares a literal on a receiver miss.
                // A method loaded before its arguments can keep its argument.
                && mv.is_none_or(|x| dropped.contains(&x))
                // tsn2p_callm_ru copies up to eight arguments on a miss.
                && args.len() <= 8
                && RE_SHARED_NATIVES.iter().any(|r| r.0 == *f)
            {
                ok.insert(a0);
            }
            // the receiver of exec / test called as the native (StrMaybe of tsn2_rep_*): the native neither keeps nor hands
            // out its receiver, and one that is neither global nor sticky has no state a nested evaluation of the site
            // (the argument's toString) could leave behind
            if let Op::CallMethod(o, k, args, mv) = &i.op
                && lits.contains(o)
                && mv.is_none_or(|x| x != *o)
                && !args.contains(o)
                && matches!(k.as_str(), "exec" | "test")
                && let Some(IPred::StrMaybe(f)) = pred.insts.get(&i.dst)
                && (*f == "tsn2_rep_exec" || *f == "tsn2_rep_test0")
                && m.blocks.iter().flat_map(|b| &b.insts).any(|d| d.dst == *o && matches!(&d.op, Op::RegExpLit(_, fl) if !fl.contains('g')))
            {
                ok.insert(*o);
            }
        }
        for (_, a) in mir::edges(b) {
            a.iter().for_each(|&x| {
                count(x);
            });
        }
        match &b.term {
            mir::Term::Branch(c, ..) => {
                count(*c);
            }
            mir::Term::Return(v) | mir::Term::Throw(v, ..) => {
                count(*v);
            }
            mir::Term::Yield { val, .. } | mir::Term::Await { val, .. } => {
                count(*val);
            }
            _ => {}
        }
    }
    let uses = uses.into_inner();
    ok.into_iter().filter(|v| uses.get(v) == Some(&1)).collect()
}

/// The name a regular expression native of a site is emitted under when the site's RegExp is predicted (src/re_pred.rs)
/// and that pattern has a matcher (regex_c.rs): `<f>+x<g><h>` (g: `g` for a global pattern, else `n`; h: the matcher's
/// name), emitted as the matcher's direct call behind a compare of the object's matcher (rt/tsn2_cold.h tsn2p_rxd_*).
/// exec / test / match: a pattern that is not global (lastIndex plays no part); replace: any; replaceAll: a global one;
/// never a sticky one; at most 16 captures (the offsets are on the stack).
fn rx_direct(s: &mut Sp, f: &'static str, o: mir::ValId, args: &[mir::ValId], dst: mir::ValId) -> Option<&'static str> {
    let base = f.strip_suffix("+u").unwrap_or(f);
    let (re, nargs) = match base {
        "tsn2_rep_test0" | "tsn2_rep_exec" => (o, 1),
        "tsn2_strp_match" => (*args.first()?, 1),
        "tsn2_strp_replace" | "tsn2_strp_replaceall" => (*args.first()?, 2),
        _ => return None,
    };
    if args.len() != nargs {
        return None;
    }
    let (p, fl) = super::re_pred::of(s.m, re)?;
    let g = fl.contains('g');
    if fl.contains('y') || (g && !base.starts_with("tsn2_strp_replace")) || (!g && base == "tsn2_strp_replaceall") {
        return None;
    }
    let (mark, ncap) = super::regex_c::mark_ncap(&p, &fl)?;
    if ncap > 16 {
        return None;
    }
    s.strs.intern(&mark);
    let h = super::emit_c::sname(&mark);
    // (`c`: no result array, State::rx_caps)
    Some(Box::leak(format!("{f}+x{}{}", if s.opt.rx_caps.contains_key(&dst) { 'c' } else if g { 'g' } else { 'n' }, &h[2..]).into_boxed_str()))
}

/// Behind a call of State::rx_caps (`l`: its value, the marker tsn2_rxc_v where the matcher ran and matched): the captures
/// the code reads, from the offsets that call left (`subj`: the string matched).
fn rx_caps_after(s: &mut Sp, dst: mir::ValId, l: LVal, subj: LVal, re: LVal) {
    let Some(ks) = s.opt.rx_caps.get(&dst).cloned() else { return };
    for k in ks {
        let c = match k {
            super::re_pred::GROUPS => push(s, LTy::V, OOp::Raw("tsn2p_rxc_groups($0, $1, $2)".into(), vec![l, re, subj], true)),
            super::re_pred::INDEX => push(s, LTy::V, OOp::Raw("tsn2p_rxc_index($0)".into(), vec![l], true)),
            _ => push(s, LTy::V, OOp::Raw(format!("tsn2p_rxc_cap($0, $1, {k})"), vec![l, subj], true)),
        };
        s.opt.rx_cap_vals.insert((dst, k), c);
    }
}

fn rep(s: &Sp, v: mir::ValId) -> Rep {
    s.pred.reps[v as usize]
}
fn is_int(t: LTy) -> bool {
    matches!(t, LTy::I32 | LTy::I64)
}
fn numeric(r: Rep) -> bool {
    matches!(r, Rep::I32 | Rep::I64 | Rep::F64)
}

/// Per function: allocate the locals of scalar-replaced objects (typed F64 when every value stored in the field is a number).
/// A group (predict_sr.rs: literals merged by one block parameter, the parameter marked `SrNew`) shares one set of locals.
pub(super) fn start(s: &mut Sp) {
    let m = s.m;
    let pred = s.pred;
    s.opt.lits = super::lir_lit::plan(m, pred);
    s.opt.mload = super::lir_mload::plan(m, pred);
    s.opt.re_shared = re_shared(m, pred, &s.opt.mload);
    s.opt.rx_caps = super::re_pred::caps_plan(m, &|dst, f| matches!(pred.insts.get(&dst), Some(IPred::StrMaybe(g) | IPred::StrNative(g)) if *g == f));
    for (&v, ip) in &pred.insts {
        if let IPred::TempNew(_, len) = ip {
            s.opt.sr_base.insert(v, s.out.locals.len() as u32);
            s.out.locals.extend(std::iter::repeat_n(LTy::F64, *len as usize));
        } else if let IPred::TempPresent(len) = ip {
            s.opt.sr_base.insert(v, s.out.locals.len() as u32);
            s.out.locals.extend(std::iter::repeat_n(LTy::V, *len as usize));
        }
    }
    let mut groups: Vec<Vec<mir::ValId>> = Vec::new();
    let mut grouped: FxHashMap<mir::ValId, ()> = FxHashMap::default();
    for (bi, b) in m.blocks.iter().enumerate() {
        for (pos, &p) in b.params.iter().enumerate() {
            if pred.insts.get(&p) != Some(&IPred::SrNew) {
                continue;
            }
            let mut g = vec![p];
            for q in &m.blocks {
                for (t, args) in mir::edges(q) {
                    if t as usize == bi && !g.contains(&args[pos]) {
                        g.push(args[pos]);
                    }
                }
            }
            for &v in &g {
                grouped.insert(v, ());
            }
            groups.push(g);
        }
    }
    for b in &m.blocks {
        for i in &b.insts {
            if matches!(i.op, Op::NewObj(..)) && pred.insts.get(&i.dst) == Some(&IPred::SrNew) && !grouped.contains_key(&i.dst) {
                groups.push(vec![i.dst]);
            }
        }
    }
    let mut lits: FxHashMap<mir::ValId, (&Vec<String>, &Vec<mir::ValId>)> = FxHashMap::default();
    for b in &m.blocks {
        for i in &b.insts {
            if let Op::NewObj(keys, vals) = &i.op {
                lits.insert(i.dst, (keys, vals));
            }
        }
    }
    for g in groups {
        let Some(sh) = g.iter().find_map(|v| lits.get(v)).map(|(keys, _)| shape_keys(keys)) else { continue };
        // representation of each field: the join of the stored values' representations
        let mut tys: Vec<Option<LTy>> = vec![None; sh.len()];
        // (numbers: I32 when every stored value is one, I64 when every one is an integer, else F64: a field of integers
        // read into integer arithmetic then takes no double round trip)
        let mut put = |slot: usize, r: Rep| {
            let t = match r {
                Rep::I32 => LTy::I32,
                Rep::I64 => LTy::I64,
                Rep::F64 => LTy::F64,
                Rep::Bool => LTy::Bool,
                _ => LTy::V,
            };
            let num = |t: LTy| matches!(t, LTy::I32 | LTy::I64 | LTy::F64);
            tys[slot] = Some(match tys[slot] {
                None => t,
                Some(o) if o == t => t,
                Some(o) if num(o) && num(t) => {
                    if o == LTy::F64 || t == LTy::F64 { LTy::F64 } else { LTy::I64 }
                }
                _ => LTy::V,
            });
        };
        for v in &g {
            if let Some((keys, vals)) = lits.get(v) {
                for (k, &x) in keys.iter().zip(vals.iter()) {
                    put(sh.iter().position(|y| y == k).unwrap(), pred.reps[x as usize]);
                }
            }
        }
        for b2 in &m.blocks {
            for j in &b2.insts {
                if let Op::SetProp(o, k, v) = &j.op {
                    if g.contains(o) {
                        put(sh.iter().position(|x| x == k).unwrap(), pred.reps[*v as usize]);
                    }
                }
            }
        }
        let base = s.out.locals.len() as u32;
        s.out.locals.extend(tys.into_iter().map(|t| t.unwrap_or(LTy::V)));
        for v in g {
            s.opt.sr_base.insert(v, base);
        }
    }
    // values read only as NumPrim operands: uses of each value, and how many of them are NumPrim operands
    let mut uses: FxHashMap<mir::ValId, (u32, u32)> = FxHashMap::default();
    for b in &m.blocks {
        for i in &b.insts {
            let np = matches!(i.op, Op::Bin(..) | Op::Unary(..) | Op::ToNum(_)) && pred.insts.get(&i.dst) == Some(&IPred::NumPrim);
            for v in super::predict::operands(&i.op) {
                let e = uses.entry(v).or_default();
                e.0 += 1;
                e.1 += np as u32;
            }
            if let mir::Exc::To(_, xs) = &i.exc {
                for v in xs {
                    uses.entry(*v).or_default().0 += 1;
                }
            }
        }
        let tv: Vec<mir::ValId> = match &b.term {
            mir::Term::Jump(_, xs) => xs.clone(),
            mir::Term::Branch(c, _, xs, _, ys) => std::iter::once(*c).chain(xs.iter().copied()).chain(ys.iter().copied()).collect(),
            mir::Term::Return(v) | mir::Term::Throw(v, ..) | mir::Term::Yield { val: v, .. } | mir::Term::Await { val: v, .. } => vec![*v],
            mir::Term::Unreachable => vec![],
        };
        for v in tv {
            uses.entry(v).or_default().0 += 1;
        }
    }
    for b in &m.blocks {
        for i in &b.insts {
            if let Op::GetProp(o, k) = &i.op
                && k == "length"
                && uses.get(o).map(|u| u.0) == Some(1)
                && pred.insts.get(o) == Some(&IPred::GNative("tsn2_object_keys"))
                && m.blocks.iter().flat_map(|b| &b.insts).any(|c| c.dst == *o && matches!(&c.op, Op::CallMethod(_, _, a, _) if a.len() == 1))
            {
                s.opt.keys_len.insert(*o);
            }
        }
    }
    s.opt.pick = lit_pick_plan(m, pred, &uses, &s.opt.lits);
    (s.opt.shr, s.opt.shr_hold) = arr_shared_plan(m, pred, &s.opt.lits, &s.opt.pick);
    s.opt.num_only = uses.into_iter().filter(|(_, (n, k))| *n > 0 && n == k).map(|(v, _)| v).collect();
    // module variables only the init touches (predict.rs finish): one local each
    for (d, r) in &pred.local_mods {
        s.opt.mod_local.insert(*d, s.out.locals.len() as u32);
        s.out.locals.push(rep_lty(*r));
    }
}

fn shape_keys(keys: &[String]) -> Vec<String> {
    let mut dk: Vec<String> = Vec::new();
    for k in keys {
        if !dk.contains(k) {
            dk.push(k.clone());
        }
    }
    dk
}

pub(super) fn use_shape(s: &mut Sp, sh: &Shape) {
    for k in &sh.keys {
        s.strs.intern(k);
    }
    if !s.out.shapes.contains(sh) {
        s.out.shapes.push(sh.clone());
    }
}

pub(super) fn set(s: &mut Sp, dst: mir::ValId, l: LVal) {
    s.map[dst as usize] = l;
}
fn push(s: &mut Sp, t: LTy, op: OOp) -> LVal {
    s.push(t, LOp::Opt(op))
}

/// Conversions to and from the integer representations (valid where the range proof holds).
pub(super) fn conv(s: &mut Sp, l: LVal, want: LTy) -> LVal {
    let from = s.ty_of(l);
    match (from, want) {
        (LTy::V, LTy::I32 | LTy::I64) => {
            // a V proven to be an integer number
            push(s, want, OOp::Unbox(want, l))
        }
        (LTy::I32 | LTy::I64, LTy::V) => {
            let f = push(s, LTy::F64, OOp::Conv(from, LTy::F64, l));
            s.push(LTy::V, LOp::BoxF64(f))
        }
        (LTy::Cell, _) | (_, LTy::Cell) => unreachable!("cell conversion"),
        _ => push(s, want, OOp::Conv(from, want, l)),
    }
}

/// Bring a value to `want` when it is a V the prediction proved narrower (unchecked unbox), else the generic conversion.
fn to_rep(s: &mut Sp, v: mir::ValId, want: LTy) -> LVal {
    let l = s.map[v as usize];
    if s.ty_of(l) == LTy::V && want != LTy::V && rep(s, v) != Rep::V {
        // This use may be conditional. Only an unbox at the definition (after)
        // can replace the original mapping for all uses, including other paths.
        let r = rep_lty(rep(s, v));
        let u = push(s, r, OOp::Unbox(r, l));
        return s.conv(u, want);
    }
    s.conv(l, want)
}

/// After a generic expansion: a V result the prediction proved to be a number/boolean is unboxed once.
pub(super) fn after(s: &mut Sp, dst: mir::ValId) {
    let l = s.map[dst as usize];
    let r = rep(s, dst);
    if s.ty_of(l) == LTy::V && matches!(r, Rep::F64 | Rep::I32 | Rep::I64 | Rep::Bool) {
        let t = rep_lty(r);
        let u = push(s, t, OOp::Unbox(t, l));
        set(s, dst, u);
    }
}

fn sig_of(s: &Sp, d: DeclId, nargs: usize) -> Sig {
    s.pred.sigs.get(&d).cloned().unwrap_or_else(|| Sig::generic(nargs as u32))
}

/// Arguments in the callee's parameter representations (missing ones: undefined, extra ones: dropped).
fn call_args(s: &mut Sp, sig: &Sig, args: &[mir::ValId]) -> Vec<LVal> {
    let mut out = Vec::new();
    for (k, &p) in sig.params.iter().enumerate() {
        let t = rep_lty(p);
        out.push(match args.get(k) {
            Some(&a) => to_rep(s, a, t),
            None => {
                let u = s.push(LTy::V, LOp::ConstUndef);
                s.conv(u, t)
            }
        });
    }
    out
}

/// the slot kind of an InstSlot access (FuncPred::kinds; 0: none)
fn kind_of(s: &Sp, v: mir::ValId) -> u8 {
    s.pred.kinds.get(&v).and_then(|k| k.first().copied()).unwrap_or(0)
}

/// TSN_V2_OPT=assume (assume.rs): an access whose receiver is a point that assumes one hidden class: its own data keys at
/// their slots, an array's length and elements, with no test.
fn assume_access(s: &mut Sp, i: &mir::Inst) -> bool {
    let fact = |s: &Sp, o: &mir::ValId| s.asm.get(o).cloned();
    match &i.op {
        Op::GetProp(o, k) => {
            let Some(h) = fact(s, o) else { return false };
            if h.kind == super::assume::K_ARRAY && k == "length" {
                let ov = s.to(*o, LTy::V);
                let l = push(s, LTy::I64, OOp::ArrLen(ov));
                set(s, i.dst, l);
                after(s, i.dst);
                return true;
            }
            let Some(at) = h.slot(k, false) else { return false };
            let ov = s.to(*o, LTy::V);
            let l = push(s, LTy::V, OOp::Raw(format!("({at})"), vec![ov], true));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        Op::SetProp(o, k, v) => {
            let Some(h) = fact(s, o) else { return false };
            let Some(at) = h.slot(k, true) else { return false };
            let ov = s.to(*o, LTy::V);
            let x = s.to(*v, LTy::V);
            let l = push(s, LTy::V, OOp::Raw(format!("({{ TsnV *s_ = &{at}; TsnV x_ = $1; *s_ = x_; if (tsn2_isheapv(x_)) tsn2_wb(s_); TSN2_UNDEF; }})"), vec![ov, x], true));
            set(s, i.dst, l);
            true
        }
        Op::GetElem(o, k) if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) => {
            let Some(h) = fact(s, o) else { return false };
            if h.kind != super::assume::K_ARRAY {
                return false;
            }
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            if s.opt.num_only.contains(&i.dst) {
                let l = push(s, LTy::F64, OOp::ArrGetIN(ov, kv, false));
                set(s, i.dst, l);
                return true;
            }
            let l = push(s, LTy::V, OOp::ArrGet(ov, kv, false));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        Op::SetElem(o, k, v) if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) => {
            let Some(h) = fact(s, o) else { return false };
            if h.kind != super::assume::K_ARRAY {
                return false;
            }
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            let x = s.to(*v, LTy::V);
            let l = push(s, LTy::V, OOp::ArrSet(ov, kv, x, false));
            set(s, i.dst, l);
            true
        }
        _ => false,
    }
}

/// The specialized expansion of a MIR instruction, if its predictions give one. True: handled.
pub(super) fn inst(s: &mut Sp, i: &mir::Inst) -> bool {
    let pred = s.pred;
    // Certified scalar storage is private to the current invocation. Each
    // execution initializes every slot, including unwritten typed-array zeros.
    match (pred.insts.get(&i.dst), &i.op) {
        (Some(IPred::TempPresent(_)), Op::NewObj(_, values)) => {
            let base = s.opt.sr_base[&i.dst];
            for (j, &v) in values.iter().enumerate() {
                let x = s.to(v, LTy::V);
                push(s, LTy::V, OOp::LocalSet(base + j as u32, x));
            }
            let present = s.push(LTy::Bool, LOp::ConstBool(true));
            let boxed = s.conv(present, LTy::V);
            set(s, i.dst, boxed);
            return true;
        }
        (Some(IPred::TempRead(root, slot)), Op::GetProp(..)) => {
            let x = push(s, LTy::V, OOp::LocalGet(s.opt.sr_base[root] + slot));
            set(s, i.dst, x);
            after(s, i.dst);
            return true;
        }
        (Some(IPred::TempNew(_, len)), op) => {
            let base = s.opt.sr_base[&i.dst];
            for index in 0..*len {
                let x = match op {
                    Op::NewArr(xs) | Op::NewObj(_, xs) => to_rep(s, xs[index as usize], LTy::F64),
                    Op::Construct(..) => s.push(LTy::F64, LOp::ConstF64(0.0)),
                    _ => unreachable!(),
                };
                push(s, LTy::V, OOp::LocalSet(base + index, x));
            }
            let unused = s.push(LTy::V, LOp::ConstUndef);
            set(s, i.dst, unused);
            return true;
        }
        (Some(IPred::TempSlot(slot)), Op::GetElem(o, _) | Op::GetProp(o, _)) => {
            let x = push(s, LTy::F64, OOp::LocalGet(s.opt.sr_base[o] + slot));
            // Match tsn2p_ta_load on float views. Ordinary slots preserve
            // both valid arithmetic NaN signs, like tsn2_numr.
            let value = match pred.insts.get(o) {
                Some(IPred::TempNew(crate::mir_temps::Kind::F32 | crate::mir_temps::Kind::F64, _)) =>
                    push(s, LTy::F64, OOp::MathFn("tsn2_canon", x)),
                _ => x,
            };
            set(s, i.dst, value);
            return true;
        }
        (Some(IPred::TempSlot(slot)), Op::SetElem(o, _, v) | Op::SetProp(o, _, v)) => {
            let mut x = to_rep(s, *v, LTy::F64);
            if matches!(pred.insts.get(o), Some(IPred::TempNew(crate::mir_temps::Kind::F32, _))) {
                x = push(s, LTy::F64, OOp::MathFn("tsn2p_fround", x));
            }
            let write = push(s, LTy::V, OOp::LocalSet(s.opt.sr_base[o] + slot, x));
            set(s, i.dst, write);
            return true;
        }
        (Some(IPred::TempLength(n)), Op::GetProp(..)) => {
            let value = s.push(LTy::F64, LOp::ConstF64(*n as f64));
            let x = s.conv(value, rep_lty(rep(s, i.dst)));
            set(s, i.dst, x);
            return true;
        }
        (Some(IPred::TempTest(truth)), _) => {
            let x = s.push(LTy::Bool, LOp::ConstBool(*truth));
            set(s, i.dst, x);
            return true;
        }
        _ => {}
    }
    // the length of an `Object.keys(x)` lowered to its count (State::keys_len)
    if let Op::GetProp(o, k) = &i.op
        && k == "length"
        && let Some(&n) = s.opt.keys_n.get(o)
    {
        let want = rep_lty(rep(s, i.dst));
        let l = if want == LTy::I64 { n } else { conv(s, n, want) };
        set(s, i.dst, l);
        return true;
    }
    // an element of an array literal that nothing else sees (State::pick)
    if let Op::GetElem(o, k) = &i.op
        && let Some(xs) = s.opt.pick.get(o).cloned()
    {
        let mut args = Vec::with_capacity(xs.len() + 1);
        let f = if numeric(rep(s, *k)) {
            args.push(s.to(*k, LTy::F64));
            "tsn2p_lit_pickd"
        } else {
            args.push(s.to(*k, LTy::V));
            "tsn2p_lit_pick"
        };
        for x in &xs {
            args.push(s.to(*x, LTy::V));
        }
        let text = format!("{f}({})", (0..args.len()).map(|n| format!("${n}")).collect::<Vec<_>>().join(", "));
        let l = push(s, LTy::V, OOp::Raw(text, args, false));
        set(s, i.dst, l);
        after(s, i.dst);
        return true;
    }
    // an array literal of constants made once per site, and an element read of one (State::shr, arr_shared_plan)
    if let Op::NewArr(xs) = &i.op
        && let Some(&f64) = s.opt.shr.get(&i.dst)
    {
        let t = if f64 { LTy::F64 } else { LTy::V };
        let args: Vec<LVal> = xs.iter().map(|&x| if f64 { to_rep(s, x, t) } else { s.to(x, t) }).collect();
        let list = (0..args.len()).map(|n| format!("${n}")).collect::<Vec<_>>().join(", ");
        let make = if f64 { format!("tsn2p_new_arr_f64({}, (const double[]){{{list}}})", args.len()) } else { format!("tsn2_new_arr({}, (const TsnV[]){{{list}}})", args.len()) };
        let l = push(s, LTy::V, OOp::Raw(format!("({{ static TsnV ca_; __builtin_expect(ca_ != 0, 1) ? ca_ : (ca_ = {make}); }})"), args, true));
        set(s, i.dst, l);
        after(s, i.dst);
        return true;
    }
    if let Op::GetElem(o, k) = &i.op
        && s.opt.shr_hold.contains(o)
    {
        let ov = s.to(*o, LTy::V);
        let l = if numeric(rep(s, *k)) {
            let kv = s.to(*k, LTy::F64);
            push(s, LTy::V, OOp::ArrGetShr(ov, kv))
        } else {
            let kv = s.to(*k, LTy::V);
            push(s, LTy::V, OOp::Raw("tsn2p_shr_get($0, $1)".into(), vec![ov, kv], false))
        };
        set(s, i.dst, l);
        after(s, i.dst);
        return true;
    }
    // a capture of a match that made no result array (State::rx_caps): the value made behind the call; the element of the
    // array where the call went the general way
    if let Op::GetElem(o, k) = &i.op
        && s.opt.rx_caps.contains_key(o)
        && let Some(Op::Const(mir::Const::Num(d))) = s.m.blocks.iter().flat_map(|b| &b.insts).find(|x| x.dst == *k).map(|x| &x.op)
        && let Some(&c) = s.opt.rx_cap_vals.get(&(*o, *d as u32))
    {
        let ov = s.to(*o, LTy::V);
        let l = push(s, LTy::V, OOp::Raw(format!("tsn2p_rxc_get($0, $1, {})", *d as u32), vec![ov, c], false));
        set(s, i.dst, l);
        after(s, i.dst);
        return true;
    }
    if let Op::GetProp(o, k) = &i.op
        && (k == "groups" || k == "index")
        && let Some(&c) = s.opt.rx_cap_vals.get(&(*o, if k == "groups" { super::re_pred::GROUPS } else { super::re_pred::INDEX }))
    {
        let ov = s.to(*o, LTy::V);
        let l = push(s, LTy::V, OOp::Raw(format!("tsn2p_rxc_getk($0, $1, tsn2_k_{k})"), vec![ov, c], false));
        set(s, i.dst, l);
        after(s, i.dst);
        return true;
    }
    let ip = pred.insts.get(&i.dst);
    if pred.pure_loads.contains(&i.dst)
        && let Op::GetProp(..) | Op::Global(_) = i.op
    {
        // proof rule (b): a pure [[Get]] whose value nobody uses
        let u = s.push(LTy::V, LOp::ConstUndef);
        set(s, i.dst, u);
        return true;
    }
    if super::lir_mload::inst(s, i) {
        return true;
    }
    if super::lir_contract::inst(s, i) {
        return true;
    }
    if !s.asm.is_empty() && assume_access(s, i) {
        return true;
    }
    match (&i.op, ip) {
        (Op::TypeChk(v, c), _) if c.kind == super::types::Kind::Assume => {
            let t = rep_lty(rep(s, i.dst));
            let l = s.map[*v as usize];
            let proven = matches!(ip, Some(IPred::TyProven));
            let l = match super::assume::check_text(c, t).filter(|_| !proven) {
                Some(text) => {
                    let x = s.conv(l, LTy::V);
                    push(s, t, OOp::Raw(text, vec![x], true))
                }
                None => {
                    if s.ty_of(l) == LTy::V && t != LTy::V {
                        push(s, t, OOp::Unbox(t, l))
                    } else {
                        s.conv(l, t)
                    }
                }
            };
            set(s, i.dst, l);
            true
        }
        // (a field check the solve does not use, predict_class.rs field_ok: nothing, in count mode too)
        (Op::TypeChk(v, c), Some(IPred::TyPass)) if c.kind == super::types::Kind::Field => {
            let l = s.map[*v as usize];
            let l = s.conv(l, rep_lty(rep(s, i.dst)));
            set(s, i.dst, l);
            true
        }
        (Op::TypeChk(v, c), _) => {
            let l = super::lir_typechk::type_chk(s, *v, c, matches!(ip, Some(IPred::TyProven | IPred::TyPass)), rep_lty(rep(s, i.dst)));
            set(s, i.dst, l);
            true
        }
        (Op::Param(n), _) => {
            let t = rep_lty(pred.sig.params[*n as usize]);
            let l = s.push(t, LOp::Param(*n));
            set(s, i.dst, l);
            if t == LTy::V {
                after(s, i.dst);
            }
            true
        }
        (Op::LoadModVar(d), _) if pred.const_mods.contains_key(d) => {
            let c = pred.const_mods[d];
            let f = s.push(LTy::F64, LOp::ConstF64(c));
            let l = match rep_lty(pred.reps[i.dst as usize]) {
                LTy::I32 => push(s, LTy::I32, OOp::Conv(LTy::F64, LTy::I32, f)),
                LTy::I64 => push(s, LTy::I64, OOp::Conv(LTy::F64, LTy::I64, f)),
                LTy::F64 => f,
                LTy::V => s.push(LTy::V, LOp::BoxF64(f)),
                _ => unreachable!(),
            };
            set(s, i.dst, l);
            true
        }
        (Op::LoadModVar(d), _) if s.opt.mod_local.contains_key(d) => {
            let k = s.opt.mod_local[d];
            let t = s.out.locals[k as usize];
            let l = push(s, t, OOp::LocalGet(k));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::StoreModVar(d, v), _) if s.opt.mod_local.contains_key(d) => {
            let k = s.opt.mod_local[d];
            let t = s.out.locals[k as usize];
            let x = to_rep(s, *v, t);
            let l = push(s, LTy::V, OOp::LocalSet(k, x));
            set(s, i.dst, l);
            true
        }
        (Op::LoadModVar(d), _) if pred.mods.contains_key(d) => {
            let t = rep_lty(pred.mods[d]);
            let l = s.push(t, LOp::LoadMod(*d));
            set(s, i.dst, l);
            if !s.out.mods.contains(&(*d, t)) {
                s.out.mods.push((*d, t));
            }
            true
        }
        (Op::StoreModVar(d, v), _) if pred.mods.contains_key(d) => {
            let t = rep_lty(pred.mods[d]);
            let x = to_rep(s, *v, t);
            let l = s.push(LTy::V, LOp::StoreMod(*d, x));
            set(s, i.dst, l);
            if !s.out.mods.contains(&(*d, t)) {
                s.out.mods.push((*d, t));
            }
            true
        }
        (Op::CallDirect(d, args), _) => {
            let sig = sig_of(s, *d, args.len());
            let a = call_args(s, &sig, args);
            let l = push(s, rep_lty(sig.ret), OOp::Call { d: *d, env: None, this: None, args: a });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::Call(f, t, args), Some(IPred::Direct(d))) => {
            let fv = s.to(*f, LTy::V);
            let tv = Some(s.to(*t, LTy::V));
            let sig = sig_of(s, *d, args.len());
            let a = call_args(s, &sig, args);
            let l = push(s, rep_lty(sig.ret), OOp::Call { d: *d, env: Some(fv), this: tv, args: a });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, k, args, m), Some(IPred::Direct(d))) => {
            let ov = s.to(*o, LTy::V);
            // (proof rule (b): the load is pure and the method needs no environment)
            let env = if pred.null_loads.contains(&i.dst) {
                // (the test stands where JS loads the method: lir_mload.rs; here when the load was folded into the call)
                if m.is_none_or(|m| s.opt.mload.contains(&m)) {
                    let ki = s.strs.intern(k);
                    push(s, LTy::V, OOp::MethodChkN(ov, ki, *d));
                }
                None
            } else if let Some(f) = super::lir_mload::loaded(s, *m) {
                Some(f)
            } else if pred.pure_loads.contains(&i.dst) {
                let ki = s.strs.intern(k);
                push(s, LTy::V, OOp::MethodChk(ov, ki, *d));
                None
            } else {
                let site = s.site();
                let ki = s.strs.intern(k);
                Some(push(s, LTy::V, OOp::GetM(site, ov, ki)))
            };
            let sig = sig_of(s, *d, args.len());
            let a = call_args(s, &sig, args);
            let l = push(s, rep_lty(sig.ret), OOp::Call { d: *d, env, this: Some(ov), args: a });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::Call(f, t, args), Some(IPred::DirectMaybe(d))) => {
            let fv = s.to(*f, LTy::V);
            let tv = Some(s.to(*t, LTy::V));
            let sig = sig_of(s, *d, args.len());
            let a = call_args(s, &sig, args);
            let ret = rep_lty(sig.ret);
            let l = push(s, ret, OOp::CallMaybe { d: *d, f: fv, this: tv, args: a, ret });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::Call(f, t, args), Some(IPred::DirectGuard(d))) => {
            let sig = sig_of(s, *d, args.len());
            // (as ProtoDirect: a typed parameter takes an argument proven of that kind here)
            let fits = |s: &Sp, k: usize, p: Rep| p == Rep::V || args.get(k).is_some_and(|&x| rep(s, x) != Rep::V && (rep(s, x) == Rep::Bool) == (p == Rep::Bool));
            if !sig.params.iter().enumerate().all(|(k, &p)| fits(s, k, p)) {
                return false;
            }
            let fv = s.to(*f, LTy::V);
            let tv = s.to(*t, LTy::V);
            let a = call_args(s, &sig, args);
            let va: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let ret = rep_lty(sig.ret);
            let l = push(s, LTy::V, OOp::CallG { d: *d, f: fv, this: tv, args: a, va, ret });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethodElem(o, k, args, m), Some(IPred::DirectMaybe(d))) if numeric(rep(s, *k)) => {
            let ov = s.to(*o, LTy::V);
            let fv = if let Some(f) = super::lir_mload::loaded(s, *m) {
                f
            } else if is_int(rep_lty(rep(s, *k))) {
                let kv = to_rep(s, *k, LTy::I64);
                push(s, LTy::V, OOp::ArrGet(ov, kv, false))
            } else {
                let kv = s.to(*k, LTy::F64);
                push(s, LTy::V, OOp::ArrGetD(ov, kv, false))
            };
            let sig = sig_of(s, *d, args.len());
            let a = call_args(s, &sig, args);
            let ret = rep_lty(sig.ret);
            let l = push(s, ret, OOp::CallMaybe { d: *d, f: fv, this: Some(ov), args: a, ret });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethodElem(o, k, args, m), Some(IPred::Arr)) if numeric(rep(s, *k)) && super::lir_mload::loaded(s, *m).is_none() => {
            // `arr[i](...)` on a proven array: the element by its number key, then the generic call with `this` = the array
            let ov = s.to(*o, LTy::V);
            let kv = s.to(*k, LTy::F64);
            let fv = push(s, LTy::V, OOp::ArrGetD(ov, kv, false));
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let l = s.push(LTy::V, LOp::Call(fv, ov, a));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, k, args, m), Some(IPred::ProtoIC)) if super::lir_mload::loaded(s, *m).is_none() => {
            let ov = s.to(*o, LTy::V);
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let site = s.site();
            let ki = s.strs.intern(k);
            let l = push(s, LTy::V, OOp::CallM(site, ov, ki, a));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, k, args, m), Some(IPred::ProtoDirect(d) | IPred::ProtoCha(d))) => {
            let ov = s.to(*o, LTy::V);
            let sig = sig_of(s, *d, args.len());
            // a typed parameter takes an argument proven of that kind here (the hierarchy's sites: the arguments flowed into
            // the parameters, predict.rs); any other site (driver.rs cold_proto_g: a lib method) calls through the IC
            let fits = |s: &Sp, k: usize, p: Rep| p == Rep::V || args.get(k).is_some_and(|&x| rep(s, x) != Rep::V && (rep(s, x) == Rep::Bool) == (p == Rep::Bool));
            if !sig.params.iter().enumerate().all(|(k, &p)| fits(s, k, p)) {
                let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
                let ki = s.strs.intern(k);
                let l = match super::lir_mload::loaded(s, *m) {
                    Some(f) => push(s, LTy::V, OOp::CallMF(f, ov, ki, a)),
                    None => {
                        let site = s.site();
                        push(s, LTy::V, OOp::CallM(site, ov, ki, a))
                    }
                };
                set(s, i.dst, l);
                after(s, i.dst);
                return true;
            }
            // (the arguments in the callee's representations: they flowed into its parameters (predict.rs), so the
            // conversions are unboxings of values of those kinds, done before the identity test)
            let a = call_args(s, &sig, args);
            let va: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let ret = rep_lty(sig.ret);
            let site = s.site();
            let ki = s.strs.intern(k);
            let l = match super::lir_mload::loaded(s, *m) {
                Some(f) => push(s, LTy::V, OOp::CallMDF(f, ov, ki, *d, a, va, ret)),
                None => push(s, LTy::V, OOp::CallMD(site, ov, ki, *d, a, va, ret)),
            };
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::ArrF64)) => {
            let ov = s.to(*o, LTy::V);
            let x = to_rep(s, args[0], LTy::F64);
            let l = push(s, LTy::I64, OOp::ArrPushF(ov, x));
            set(s, i.dst, l);
            true
        }
        (Op::NewArr(xs), None) if pred.stack.contains_key(&i.dst) => {
            let vs: Vec<LVal> = xs.iter().map(|&x| s.to(x, LTy::V)).collect();
            let l = push(s, LTy::V, OOp::NewArrStk(vs, i.dst, super::mir_escape::arr_cap(xs.len())));
            set(s, i.dst, l);
            true
        }
        (Op::NewArr(xs), Some(IPred::NewArrF64)) => {
            let vs: Vec<LVal> = xs.iter().map(|&x| to_rep(s, x, LTy::F64)).collect();
            let l = push(s, LTy::V, OOp::NewArrF(vs));
            set(s, i.dst, l);
            true
        }
        (Op::GetElem(o, k), Some(IPred::ArrF64)) if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) => {
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            if s.opt.num_only.contains(&i.dst) {
                let l = push(s, LTy::F64, OOp::ArrGetFN(ov, kv));
                set(s, i.dst, l);
                return true;
            }
            let l = push(s, LTy::V, OOp::ArrGetF(ov, kv));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetElem(o, k, v), Some(IPred::ArrF64)) if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) => {
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            let x = to_rep(s, *v, LTy::F64);
            let l = push(s, LTy::V, OOp::ArrSetF(ov, kv, x));
            set(s, i.dst, l);
            true
        }
        (Op::GetElem(o, k), Some(IPred::Ta(ek))) => {
            // (an integer key as I64; a double key as F64; a tagged key as V: tsn2p_ta_get_v preserves Ta::Kind(ek))
            let ov = s.to(*o, LTy::V);
            let kt = if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) {
                LTy::I64
            } else if numeric(rep(s, *k)) || s.ty_of(s.map[*k as usize]) == LTy::F64 {
                LTy::F64
            } else {
                LTy::V
            };
            let kv = if kt == LTy::V { s.to(*k, LTy::V) } else { to_rep(s, *k, kt) };
            let n = kt != LTy::V && s.opt.num_only.contains(&i.dst);
            let l = push(s, if n { LTy::F64 } else { LTy::V }, OOp::TaGet(ov, kv, *ek, n as u8));
            set(s, i.dst, l);
            if !n {
                after(s, i.dst);
            }
            true
        }
        // (predict_pspec.rs wrap_adds: an integer kind, the key's rep an integer)
        (Op::GetElem(o, k), Some(IPred::TaW(ek))) => {
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            let l = push(s, LTy::I64, OOp::TaGet(ov, kv, *ek, 3));
            set(s, i.dst, l);
            true
        }
        (Op::Bin(op, a, b), Some(IPred::WAdd)) => {
            let x = to_rep(s, *a, LTy::I64);
            let y = to_rep(s, *b, LTy::I64);
            let f = if *op == BinOp::Sub { "tsn2p_wsub($0, $1)" } else { "tsn2p_wadd($0, $1)" };
            let l = push(s, LTy::I32, OOp::Raw(f.into(), vec![x, y], true));
            set(s, i.dst, l);
            true
        }
        // (predict_pspec.rs int_charcodes made the key's rep an integer)
        (Op::GetElem(o, k), Some(IPred::TaI32(ek))) => {
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            let l = push(s, LTy::I32, OOp::TaGet(ov, kv, *ek, 2));
            set(s, i.dst, l);
            true
        }
        (Op::SetElem(o, k, v), Some(IPred::Ta(ek))) => {
            let ov = s.to(*o, LTy::V);
            let kt = if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) {
                LTy::I64
            } else if numeric(rep(s, *k)) || s.ty_of(s.map[*k as usize]) == LTy::F64 {
                LTy::F64
            } else {
                LTy::V
            };
            let kv = if kt == LTy::V { s.to(*k, LTy::V) } else { to_rep(s, *k, kt) };
            let vr = rep(s, *v);
            let vt = if *ek <= 6 && (is_int(rep_lty(vr)) || is_int(s.ty_of(s.map[*v as usize]))) {
                LTy::I64
            } else if numeric(vr) || s.ty_of(s.map[*v as usize]) == LTy::F64 {
                LTy::F64
            } else {
                LTy::V
            };
            let x = if vt == LTy::V { s.to(*v, LTy::V) } else { to_rep(s, *v, vt) };
            let l = push(s, LTy::V, OOp::TaSet(ov, kv, x, *ek));
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(o, k, args, _), Some(IPred::ArrIter(d))) => {
            let kind = match k.as_str() {
                "forEach" => 0,
                "map" => 1,
                "filter" => 2,
                _ => 3,
            };
            let arr = s.to(*o, LTy::V);
            let cb = s.to(args[0], LTy::V);
            let init = args.get(1).map(|&x| s.to(x, LTy::V));
            let sig = sig_of(s, *d, if kind == 3 { 4 } else { 3 });
            let ptys = sig.params.iter().map(|&r| rep_lty(r)).collect();
            let l = push(s, LTy::V, OOp::ArrIter { kind, d: *d, arr, cb, init, ptys, ret: rep_lty(sig.ret) });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::ArrPush)) => {
            let ov = s.to(*o, LTy::V);
            let x = s.to(args[0], LTy::V);
            let l = push(s, LTy::I64, OOp::ArrPush(ov, x));
            set(s, i.dst, l);
            true
        }
        (Op::Construct(f, args, _, text), Some(IPred::NewInst(d, keys) | IPred::NewInstG(d, keys))) => {
            let guard = matches!(pred.insts.get(&i.dst), Some(IPred::NewInstG(..)));
            let fv = s.to(*f, LTy::V);
            let sig = sig_of(s, *d, args.len());
            let a = call_args(s, &sig, args);
            let site = s.site();
            let ks: Vec<u32> = keys.iter().map(|k| s.strs.intern(k)).collect();
            let ret = rep_lty(sig.ret);
            let text = s.strs.intern(text);
            let stk = if guard { None } else { pred.stack.get(&i.dst).map(|&cap| (i.dst, cap)) };
            let kinds = if guard { vec![] } else { s.pred.kinds.get(&i.dst).cloned().unwrap_or_default() };
            let l = push(s, LTy::V, OOp::NewInst { d: *d, site, ctor: fv, keys: ks, args: a, ret, text, stk, kinds, guard });
            set(s, i.dst, l);
            true
        }
        (Op::NewObj(keys, vals), Some(IPred::EmptyRo)) if keys.is_empty() && vals.is_empty() => {
            let l = push(s, LTy::V, OOp::Raw("tsn2_empty_ro".into(), Vec::new(), true));
            set(s, i.dst, l);
            true
        }
        (Op::NewObj(keys, vals), Some(IPred::NewLit(sh))) => {
            let slots: Vec<u32> = keys.iter().map(|k| sh.keys.iter().position(|x| x == k).unwrap() as u32).collect();
            let vs: Vec<LVal> = vals.iter().map(|&v| s.to(v, LTy::V)).collect();
            use_shape(s, sh);
            let stk = pred.stack.contains_key(&i.dst).then_some(i.dst);
            let far = pred.lit_far.contains(&i.dst);
            let l = push(s, LTy::V, OOp::NewLit(sh.clone(), slots, vs, stk, far));
            set(s, i.dst, l);
            true
        }
        (Op::NewObj(keys, vals), Some(IPred::SrNew)) => {
            let base = s.opt.sr_base[&i.dst];
            let sh = shape_keys(keys);
            for (k, &v) in keys.iter().zip(vals) {
                let slot = sh.iter().position(|x| x == k).unwrap() as u32;
                let t = s.out.locals[(base + slot) as usize];
                let x = to_rep(s, v, t);
                push(s, LTy::V, OOp::LocalSet(base + slot, x));
            }
            let u = s.push(LTy::V, LOp::ConstUndef); // the object itself is never used as a value
            set(s, i.dst, u);
            true
        }
        (Op::GetProp(o, _), Some(IPred::SrField(slot))) => {
            let n = s.opt.sr_base[o] + slot;
            let t = s.out.locals[n as usize];
            let l = push(s, t, OOp::LocalGet(n));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetProp(o, _, v), Some(IPred::SrField(slot))) => {
            let n = s.opt.sr_base[o] + slot;
            let t = s.out.locals[n as usize];
            let x = to_rep(s, *v, t);
            let l = push(s, LTy::V, OOp::LocalSet(n, x));
            set(s, i.dst, l);
            true
        }
        (Op::GetProp(o, k), Some(IPred::InstSlot(d, slot, proven))) => {
            let ov = s.to(*o, LTy::V);
            let site = s.site();
            let ki = s.strs.intern(k);
            let l = push(s, LTy::V, OOp::InstGet { site, o: ov, k: ki, d: *d, slot: *slot, proven: *proven, kind: kind_of(s, i.dst) });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetProp(o, k, v), Some(IPred::InstSlot(d, slot, proven))) => {
            let ov = s.to(*o, LTy::V);
            let x = s.to(*v, LTy::V);
            let site = s.site();
            let ki = s.strs.intern(k);
            let l = push(s, LTy::V, OOp::InstSet { site, o: ov, k: ki, d: *d, slot: *slot, v: x, proven: *proven, kind: kind_of(s, i.dst) });
            set(s, i.dst, l);
            true
        }
        (Op::Class(mir::ClassOp::DefineField, xs), Some(IPred::InstSlot(d, slot, proven))) => {
            let Some(Op::Const(mir::Const::Str(k))) = s.m.blocks.iter().flat_map(|b| b.insts.iter()).find(|j| j.dst == xs[1]).map(|j| &j.op) else { return false };
            // (a function value gets the key as its name, like tsn2_def_field; a number / boolean cannot be one)
            let named = !matches!(rep(s, xs[2]), Rep::F64 | Rep::I32 | Rep::I64 | Rep::Bool);
            let ov = s.to(xs[0], LTy::V);
            let kv = s.to(xs[1], LTy::V);
            let x = s.to(xs[2], LTy::V);
            let ki = s.strs.intern(k);
            let l = push(s, LTy::V, OOp::InstDef { o: ov, kv, k: ki, d: *d, slot: *slot, v: x, named, proven: *proven, kind: kind_of(s, i.dst) });
            set(s, i.dst, l);
            true
        }
        (Op::GetProp(o, k), Some(p)) => {
            let ov = s.to(*o, LTy::V);
            let l = match p {
                IPred::Slot(sh, slot) => {
                    use_shape(s, sh);
                    push(s, LTy::V, OOp::LoadSlot(ov, *slot, sh.clone()))
                }
                IPred::Guard(list) => {
                    for (sh, _) in list {
                        use_shape(s, sh);
                    }
                    let site = s.site();
                    let ki = s.strs.intern(k);
                    push(s, LTy::V, OOp::GetGuard(site, ov, ki, list.clone()))
                }
                IPred::Arr if k == "length" => push(s, LTy::I64, OOp::ArrLen(ov)),
                IPred::TaLen if k == "length" => push(s, LTy::I64, OOp::TaLen(ov)),
                IPred::StrLen => push(s, LTy::I64, OOp::StrLen(ov)),
                IPred::ProtoIC => {
                    let site = s.site();
                    let ki = s.strs.intern(k);
                    push(s, LTy::V, OOp::GetM(site, ov, ki))
                }
                IPred::GetterField(d, field) => {
                    let site = s.site();
                    let ki = s.strs.intern(k);
                    let fk = s.strs.intern(field);
                    push(s, LTy::V, OOp::LoadM(site, ov, ki, LoadMK::GetterField(*d, fk)))
                }
                IPred::ProtoICP => {
                    let site = s.site();
                    let ki = s.strs.intern(k);
                    push(s, LTy::V, OOp::LoadM(site, ov, ki, LoadMK::Proto))
                }
                _ => return false,
            };
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetProp(o, k, v), Some(p @ (IPred::Slot(..) | IPred::Guard(_)))) => {
            let ov = s.to(*o, LTy::V);
            let x = s.to(*v, LTy::V);
            let l = match p {
                IPred::Slot(sh, slot) => {
                    use_shape(s, sh);
                    push(s, LTy::V, OOp::StoreSlot(ov, *slot, sh.clone(), x))
                }
                IPred::Guard(list) => {
                    for (sh, _) in list {
                        use_shape(s, sh);
                    }
                    let site = s.site();
                    let ki = s.strs.intern(k);
                    push(s, LTy::V, OOp::SetGuard(site, ov, ki, list.clone(), x))
                }
                _ => unreachable!(),
            };
            set(s, i.dst, l);
            true
        }
        // an array (or undefined / null: IPred::ArrMaybe, checked) by an integer key
        (Op::GetElem(o, k), Some(p @ (IPred::Arr | IPred::ArrMaybe))) if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) => {
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            let c = *p == IPred::ArrMaybe;
            if s.opt.num_only.contains(&i.dst) {
                // every use is a number operation: the element's number, read by its kind (no tagged value)
                let l = push(s, LTy::F64, OOp::ArrGetIN(ov, kv, c));
                set(s, i.dst, l);
                return true;
            }
            let l = push(s, LTy::V, OOp::ArrGet(ov, kv, c));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetElem(o, k, v), Some(p @ (IPred::Arr | IPred::ArrMaybe))) if is_int(rep_lty(rep(s, *k))) || is_int(s.ty_of(s.map[*k as usize])) => {
            let ov = s.to(*o, LTy::V);
            let kv = to_rep(s, *k, LTy::I64);
            let x = s.to(*v, LTy::V);
            let l = push(s, LTy::V, OOp::ArrSet(ov, kv, x, *p == IPred::ArrMaybe));
            set(s, i.dst, l);
            true
        }
        (Op::GetElem(o, k), Some(p)) if (*p == IPred::Arr || *p == IPred::ArrMaybe) && numeric(rep(s, *k)) => {
            let ov = s.to(*o, LTy::V);
            let kv = s.to(*k, LTy::F64);
            if s.opt.num_only.contains(&i.dst) {
                let l = push(s, LTy::F64, OOp::ArrGetDN(ov, kv, *p == IPred::ArrMaybe));
                set(s, i.dst, l);
                return true;
            }
            let l = push(s, LTy::V, OOp::ArrGetD(ov, kv, *p == IPred::ArrMaybe));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetElem(o, k, v), Some(p)) if (*p == IPred::Arr || *p == IPred::ArrMaybe) && numeric(rep(s, *k)) => {
            let ov = s.to(*o, LTy::V);
            let kv = s.to(*k, LTy::F64);
            let x = s.to(*v, LTy::V);
            let l = push(s, LTy::V, OOp::ArrSetD(ov, kv, x, *p == IPred::ArrMaybe));
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::StrNative(f))) if str_typed(s, f, args).is_some() => {
            let (cf, ret, kinds) = str_typed(s, f, args).unwrap();
            let ov = s.to(*o, LTy::V);
            let mut a = Vec::new();
            for (&x, k) in args.iter().zip(kinds.bytes()) {
                let t = match k {
                    b'v' => LTy::V,
                    _ if rep(s, x) == Rep::F64 => LTy::F64,
                    _ => LTy::I64,
                };
                a.push((t, to_rep(s, x, t)));
            }
            let l = push(s, ret, OOp::StrFn(cf, ret, ov, a));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::StrNative(f))) => {
            let ov = s.to(*o, LTy::V);
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let f = rx_direct(s, f, *o, args, i.dst).unwrap_or(f);
            let re = a.first().copied();
            let l = push(s, LTy::V, OOp::CallNative(f, ov, a));
            set(s, i.dst, l);
            after(s, i.dst);
            if let (Some(r), true) = (re, f.contains("+xc")) {
                rx_caps_after(s, i.dst, l, ov, r);
            }
            true
        }
        // Math.imul whose result is kept as an int32/int64 (or int operands): wrapping product of ToInt32s, no double roundtrip
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFn("tsn2p_imul")))
            if super::predict::pspec::mode().int && (is_int(rep_lty(rep(s, i.dst))) || args.iter().any(|&a| is_int(rep_lty(rep(s, a))))) =>
        {
            let x = to_i32(s, args[0]);
            let y = to_i32(s, args[1]);
            let q = push(s, LTy::I32, OOp::Raw("(int32_t)((uint32_t)$0 * (uint32_t)$1)".into(), vec![x, y], true));
            let want = match rep(s, i.dst) {
                Rep::I32 => LTy::I32,
                Rep::I64 => LTy::I64,
                _ => LTy::F64,
            };
            let l = s.conv(q, want);
            set(s, i.dst, l);
            true
        }
        // Math.clz32: leading zero count in integers, avoiding double->tsn2_toi32->double roundtrips
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFn("tsn2p_clz32")))
            if super::predict::pspec::mode().int && (is_int(rep_lty(rep(s, i.dst))) || is_int(rep_lty(rep(s, args[0])))) =>
        {
            let x = to_i32(s, args[0]);
            let q = push(s, LTy::I32, OOp::Raw("($0 ? __builtin_clz((uint32_t)$0) : 32)".into(), vec![x], true));
            let want = match rep(s, i.dst) {
                Rep::I32 => LTy::I32,
                Rep::I64 => LTy::I64,
                _ => LTy::F64,
            };
            let l = s.conv(q, want);
            set(s, i.dst, l);
            true
        }
        // DataView.prototype.get<T>(off[, le]): inline unaligned read behind tsn2_isdv0, fallback to generic method call
        (Op::CallMethod(o, k, args, m), Some(IPred::DvGet(ek))) if super::lir_mload::loaded(s, *m).is_none() => {
            let ov = s.to(*o, LTy::V);
            let off_ty = if is_int(rep_lty(rep(s, args[0]))) || is_int(s.ty_of(s.map[args[0] as usize])) {
                LTy::I64
            } else if numeric(rep(s, args[0])) {
                LTy::F64
            } else {
                LTy::V
            };
            let off = to_rep(s, args[0], off_ty);
            let (le, le_val) = if args.len() < 2 {
                (Some(0u8), None)
            } else {
                match s.m.blocks.iter().flat_map(|b| b.insts.iter()).find(|x| x.dst == args[1]).map(|x| &x.op) {
                    Some(Op::Const(mir::Const::Bool(false))) => (Some(1u8), None),
                    Some(Op::Const(mir::Const::Bool(true))) => (Some(2u8), None),
                    Some(Op::Const(mir::Const::Undef)) => (Some(3u8), None),
                    _ => (None, Some(s.to(args[1], LTy::V))),
                }
            };
            let ret = match rep(s, i.dst) {
                Rep::I32 if *ek <= 6 => LTy::I32,
                Rep::I64 if *ek <= 6 => LTy::I64,
                Rep::F64 => LTy::F64,
                _ if s.opt.num_only.contains(&i.dst) => LTy::F64,
                _ => LTy::V,
            };
            let site = s.site();
            let ki = s.strs.intern(k);
            let l = push(s, ret, OOp::DvGet { site, o: ov, off, off_ty, ek: *ek, le, le_val, key: ki, ret });
            set(s, i.dst, l);
            if ret == LTy::V {
                after(s, i.dst);
            }
            true
        }
        // (a class-tested native whose method load was emitted — code runs between it and the call: the load tested the
        // receiver, LoadMK::Test)
        (Op::CallMethod(o, k, args, Some(m)), Some(IPred::StrMaybe(f) | IPred::DateMaybe(f))) if super::lir_mload::loaded(s, Some(*m)).is_some() => {
            let mv = super::lir_mload::loaded(s, Some(*m)).unwrap();
            let ov = s.to(*o, LTy::V);
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let ki = s.strs.intern(k);
            let l = push(s, LTy::V, OOp::CallNativeSM(f, mv, ov, ki, a));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(o, k, args, m), Some(IPred::StrMaybe(f) | IPred::DateMaybe(f))) if super::lir_mload::loaded(s, *m).is_none() => {
            let ov = s.to(*o, LTy::V);
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let site = s.site();
            let ki = s.strs.intern(k);
            let f = match RE_SHARED_NATIVES.iter().find(|r| r.0 == *f) {
                Some(r) if args.first().is_some_and(|a| s.opt.re_shared.contains(a)) => r.1,
                _ => f,
            };
            let f = rx_direct(s, f, *o, args, i.dst).unwrap_or(f);
            let (subj, re) = if f.starts_with("tsn2_rep_") { (a.first().copied(), Some(ov)) } else { (Some(ov), a.first().copied()) };
            let l = push(s, LTy::V, OOp::CallNativeS(site, f, ov, ki, a));
            set(s, i.dst, l);
            after(s, i.dst);
            if let (Some(x), Some(r), true) = (subj, re, f.contains("+xc")) {
                rx_caps_after(s, i.dst, l, x, r);
            }
            true
        }
        (Op::Call(_, t, args), Some(IPred::GNative(f))) => {
            let tv = s.to(*t, LTy::V);
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let l = push(s, LTy::V, OOp::CallNative(f, tv, a));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::CallMethod(_, _, args, _), Some(IPred::GNative(_))) if s.opt.keys_len.contains(&i.dst) => {
            // `Object.keys(x).length`: the keys counted when the array would be made (no code runs between the two)
            let x = s.to(args[0], LTy::V);
            let l = push(s, LTy::I64, OOp::Raw("tsn2_keys_count($0)".into(), vec![x], false));
            set(s, i.dst, l);
            s.opt.keys_n.insert(i.dst, l);
            true
        }
        // Fixed Number.isFinite and Number.isNaN on a proven number need neither a tagged call nor an exception edge.
        // Leave Number.isInteger on the NUM_FAST CallNative path so both backends keep their inline integer tests.
        (Op::CallMethod(o, _, args, _), Some(IPred::GNative(f @ ("tsn2_number_isfinite" | "tsn2_number_isnan"))))
            if args.len() == 1 && numeric(rep(s, args[0])) =>
        {
            if pred.insts.get(o) == Some(&IPred::GPin) {
                s.opt.unused_pins.insert(s.map[*o as usize]);
            }
            let x = to_rep(s, args[0], LTy::F64);
            let test = if *f == "tsn2_number_isnan" {
                LOp::F64Cmp(BinOp::StrictNe, x, x)
            } else {
                let diff = s.push(LTy::F64, LOp::F64Bin(BinOp::Sub, x, x));
                let zero = s.push(LTy::F64, LOp::ConstF64(0.0));
                LOp::F64Cmp(BinOp::StrictEq, diff, zero)
            };
            let l = s.push(LTy::Bool, test);
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::GNative(f))) => {
            let ov = s.to(*o, LTy::V);
            let a: Vec<LVal> = args.iter().map(|&x| s.to(x, LTy::V)).collect();
            let l = push(s, LTy::V, OOp::CallNative(f, ov, a));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        // Math's functions of integers (predict_natives.rs math_int gave the result an integer range): no double.
        // floor / ceil / trunc / round of an integer: the integer
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFn("tsn2p_floor" | "tsn2_floor" | "tsn2p_ceil" | "tsn2_ceil" | "tsn2p_trunc" | "tsn2_trunc" | "tsn2p_round" | "tsn2_round")))
            if args.len() == 1 && super::predict::pspec::mathint() && is_int(rep_lty(rep(s, args[0]))) && is_int(rep_lty(rep(s, i.dst))) =>
        {
            let l = to_rep(s, args[0], rep_lty(rep(s, i.dst)));
            set(s, i.dst, l);
            true
        }
        // `Math.floor(x / c)`, x an integer within ±2^53 and c a constant integer, 1 <= c <= 2^53 (the midpoint of a binary
        // search, a heap's parent index): the integer floor division (int_div_const: the double quotient's integer part is
        // the integer quotient's; c > 0: a zero quotient is +0, as 0 / c). `Math.trunc(x / c)`, `Math.ceil(x / c)`: when the
        // result is an integer by its range (x >= 0: no -0), C's division.
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFn(f @ ("tsn2p_floor" | "tsn2_floor" | "tsn2p_ceil" | "tsn2_ceil" | "tsn2p_trunc" | "tsn2_trunc"))))
            if args.len() == 1
                && super::predict::pspec::mathint()
                && int_div_const(s, args[0]).is_some_and(|(_, c)| c > 0)
                && (f.ends_with("floor") || is_int(rep_lty(rep(s, i.dst)))) =>
        {
            let (a, c) = int_div_const(s, args[0]).unwrap();
            let x = to_rep(s, a, LTy::I64);
            let e = if f.ends_with("floor") {
                format!("tsn2p_floordiv($0, INT64_C({c}))")
            } else if f.ends_with("ceil") {
                format!("(($0 + INT64_C({})) / INT64_C({c}))", c - 1)
            } else {
                format!("($0 / INT64_C({c}))")
            };
            let q = push(s, LTy::I64, OOp::Raw(e, vec![x], true));
            let want = match rep(s, i.dst) {
                Rep::I64 => LTy::I64,
                Rep::I32 => LTy::I32,
                _ => LTy::F64,
            };
            let l = s.conv(q, want);
            set(s, i.dst, l);
            true
        }
        // Math.abs / min / max of integers
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFn(f @ ("fabs" | "tsn2p_fmin" | "tsn2p_fmax"))))
            if super::predict::pspec::mathint() && args.len() == (if *f == "fabs" { 1 } else { 2 }) && is_int(rep_lty(rep(s, i.dst))) && args.iter().all(|&a| is_int(rep_lty(rep(s, a)))) =>
        {
            let xs: Vec<LVal> = args.iter().map(|&a| to_rep(s, a, LTy::I64)).collect();
            let e = match *f {
                "fabs" => "($0 < 0 ? -$0 : $0)",
                "tsn2p_fmin" => "($0 < $1 ? $0 : $1)",
                _ => "($0 > $1 ? $0 : $1)",
            };
            let q = push(s, LTy::I64, OOp::Raw(e.to_string(), xs, true));
            let l = s.conv(q, rep_lty(rep(s, i.dst)));
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFn(f))) => {
            // (every argument's ToNumber first, in order; three and more: Math.min / Math.max, a chain)
            let xs: Vec<LVal> = args.iter().map(|&a| to_num_prim(s, a)).collect();
            let l = match xs[..] {
                [x] => push(s, LTy::F64, OOp::MathFn(f, x)),
                _ => xs[1..].iter().fold(xs[0], |acc, &y| push(s, LTy::F64, OOp::MathFn2(f, acc, y))),
            };
            set(s, i.dst, l);
            true
        }
        (Op::Class(mir::ClassOp::PrivGet(_), xs), Some(IPred::InstSlot(d, slot, true))) => {
            let ov = s.to(xs[0], LTy::V);
            let site = s.site();
            let l = push(s, LTy::V, OOp::InstGet { site, o: ov, k: u32::MAX, d: *d, slot: *slot, proven: true, kind: 0 });
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::Class(mir::ClassOp::PrivSet(_), xs), Some(IPred::InstSlot(d, slot, true))) => {
            let ov = s.to(xs[0], LTy::V);
            let x = s.to(xs[2], LTy::V);
            let site = s.site();
            let l = push(s, LTy::V, OOp::InstSet { site, o: ov, k: u32::MAX, d: *d, slot: *slot, v: x, proven: true, kind: 0 });
            set(s, i.dst, l);
            true
        }
        (Op::Class(mir::ClassOp::PrivGet(_), xs), _) => {
            let (ov, nv) = (s.to(xs[0], LTy::V), s.to(xs[1], LTy::V));
            let site = s.site();
            let l = push(s, LTy::V, OOp::PrivGet(site, ov, nv));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::Class(mir::ClassOp::PrivSet(_), xs), _) => {
            let (ov, nv, x) = (s.to(xs[0], LTy::V), s.to(xs[1], LTy::V), s.to(xs[2], LTy::V));
            let site = s.site();
            let l = push(s, LTy::V, OOp::PrivSet(site, ov, nv, x));
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(_, _, args, _), Some(IPred::MathFnV(f))) => {
            let xs: Vec<LVal> = args.iter().map(|&a| to_rep(s, a, LTy::F64)).collect();
            let l = match xs[..] {
                [x] => push(s, LTy::F64, OOp::MathFn(f, x)),
                _ => xs[1..].iter().fold(xs[0], |acc, &y| push(s, LTy::F64, OOp::MathFn2(f, acc, y))),
            };
            set(s, i.dst, l);
            true
        }
        (Op::GetElem(o, k), Some(p)) if *p == IPred::Arr || *p == IPred::ArrMaybe => {
            let ov = s.to(*o, LTy::V);
            let kv = s.to(*k, LTy::V);
            let l = push(s, LTy::V, OOp::ArrGetV(ov, kv, *p == IPred::ArrMaybe));
            set(s, i.dst, l);
            after(s, i.dst);
            true
        }
        (Op::SetElem(o, k, v), Some(p)) if *p == IPred::Arr || *p == IPred::ArrMaybe => {
            let ov = s.to(*o, LTy::V);
            let kv = s.to(*k, LTy::V);
            let x = s.to(*v, LTy::V);
            let l = push(s, LTy::V, OOp::ArrSetV(ov, kv, x, *p == IPred::ArrMaybe));
            set(s, i.dst, l);
            true
        }
        // (made by each comparison: `bin`)
        (Op::GetElem(..), Some(IPred::StrElemEq)) => {
            let l = s.push(LTy::V, LOp::ConstUndef);
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(r, _, args, _), Some(IPred::StrElemIn)) => {
            let Some(Op::GetElem(o, k)) = s.m.blocks.iter().flat_map(|bl| bl.insts.iter()).find(|j| j.dst == args[0]).map(|j| j.op.clone()) else { return false };
            let lv = s.to(*r, LTy::V);
            let ov = s.to(o, LTy::V);
            let x = to_rep(s, k, LTy::F64);
            let mut l = push(s, LTy::Bool, OOp::Raw("tsn2p_strelem_in($0, $1, $2)".into(), vec![ov, x, lv], false));
            if rep(s, i.dst) == Rep::V {
                l = s.push(LTy::V, LOp::BoxBool(l));
            }
            set(s, i.dst, l);
            true
        }
        (Op::GetElem(o, k), Some(IPred::StrElem)) => {
            let ov = s.to(*o, LTy::V);
            let x = to_rep(s, *k, LTy::F64);
            let l = push(s, LTy::V, OOp::StrFn("tsn2p_strelem", LTy::V, ov, vec![(LTy::F64, x)]));
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::StrCharCodeI32)) => {
            let ov = s.to(*o, LTy::V);
            let x = to_rep(s, args[0], LTy::F64);
            let l = push(s, LTy::I32, OOp::Raw("tsn2p_charcode_i32($0, $1)".into(), vec![ov, x], true));
            set(s, i.dst, l);
            true
        }
        (Op::Global(n), Some(IPred::GPin)) => {
            // a pinned global binding (pins.rs): main set the runtime's variable from it, and nothing can replace it
            let l = push(s, LTy::V, OOp::Raw(format!("tsn2_gp_{n}"), vec![], true));
            set(s, i.dst, l);
            true
        }
        (Op::CallMethod(o, _, args, _), Some(IPred::StrCharCode)) => {
            let ov = s.to(*o, LTy::V);
            let x = to_rep(s, args[0], LTy::F64);
            let mut l = push(s, LTy::F64, OOp::StrCharCode(ov, x));
            // (in bounds, predict.rs `in_bounds`: an integer code unit)
            if matches!(rep(s, i.dst), Rep::I32 | Rep::I64) {
                l = conv(s, l, rep_lty(rep(s, i.dst)));
            }
            set(s, i.dst, l);
            true
        }
        (Op::Bin(op, a, b), Some(IPred::NumPrim)) => {
            // non-string, non-BigInt primitives: ToNumber of each (inline for numbers, runs no code), then the double operation
            let x = to_num_prim(s, *a);
            let y = to_num_prim(s, *b);
            if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr) {
                let (tx, ty) = (s.ty_of(x), s.ty_of(y));
                let x = push(s, LTy::I32, OOp::ToI32(tx, x));
                let y = push(s, LTy::I32, OOp::ToI32(ty, y));
                let l = push(s, if *op == BinOp::UShr { LTy::I64 } else { LTy::I32 }, OOp::BitBin(*op, x, y));
                set(s, i.dst, l);
                return true;
            }
            let l = if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) { s.push(LTy::F64, LOp::F64Bin(*op, x, y)) } else { s.push(LTy::Bool, LOp::F64Cmp(*op, x, y)) };
            set(s, i.dst, l);
            true
        }
        (Op::Bin(op, a, b), _) => bin(s, i.dst, *op, *a, *b),
        (Op::Unary(UnOp::Neg, a), _) if is_int(rep_lty(rep(s, i.dst))) => {
            let x = to_rep(s, *a, LTy::I64);
            let l = push(s, LTy::I64, OOp::IntNeg(x));
            set(s, i.dst, l);
            true
        }
        (Op::Unary(UnOp::BitNot, a), _) if is_int(rep_lty(rep(s, i.dst))) => {
            let x = to_i32(s, *a);
            let c = s.push(LTy::F64, LOp::ConstF64(-1.0));
            let m1 = push(s, LTy::I32, OOp::Conv(LTy::F64, LTy::I32, c));
            let l = push(s, LTy::I32, OOp::BitBin(BinOp::BitXor, x, m1));
            set(s, i.dst, l);
            true
        }
        (Op::Unary(op @ (UnOp::Inc | UnOp::Dec), a), _) if numeric(rep(s, *a)) && numeric(rep(s, i.dst)) => {
            // ++ / -- on a proven Number: integer when the range proof allows, else double
            let k = if *op == UnOp::Inc { BinOp::Add } else { BinOp::Sub };
            let one = s.push(LTy::F64, LOp::ConstF64(1.0));
            let l = if is_int(rep_lty(rep(s, i.dst))) {
                let x = to_rep(s, *a, LTy::I64);
                let c = push(s, LTy::I64, OOp::Conv(LTy::F64, LTy::I64, one));
                push(s, LTy::I64, OOp::IntBin(k, x, c))
            } else {
                let x = to_rep(s, *a, LTy::F64);
                s.push(LTy::F64, LOp::F64Bin(k, x, one))
            };
            set(s, i.dst, l);
            true
        }
        (Op::Unary(UnOp::Plus | UnOp::ToNumeric, a) | Op::ToNum(a), Some(IPred::NumPrim)) => {
            let l = to_num_prim(s, *a);
            set(s, i.dst, l);
            true
        }
        (Op::Unary(UnOp::Plus | UnOp::ToNumeric, a) | Op::ToNum(a), _) if numeric(rep(s, *a)) => {
            let t = rep_lty(rep(s, *a));
            let l = to_rep(s, *a, t);
            set(s, i.dst, l);
            true
        }
        (Op::Truthy(a), _) if rep(s, *a) == Rep::Bool => {
            let l = to_rep(s, *a, LTy::Bool);
            set(s, i.dst, l);
            true
        }
        (Op::Truthy(a), _) if numeric(rep(s, *a)) => {
            let t = rep_lty(rep(s, *a));
            let x = to_rep(s, *a, t);
            let l = s.conv(x, LTy::Bool);
            set(s, i.dst, l);
            true
        }
        _ => false,
    }
}

/// ToInt32 of an operand, as an I32
/// `x / c` whose value is only wanted as its ToInt32 (`(x / c) | 0`, `(l / 2 ** 32) | 0`): x an integer within ±2^53
/// (Rep I32 / I64), c a constant integer, 1 <= |c| <= 2^53. The double quotient's error is below 1 / |c|, the distance of a
/// non-integral x / c from the nearest integer, so its integer part is the integer division's (C: towards zero, as
/// ToInt32), and a -0 quotient is 0 either way. The operands: x as an int64 and c.
fn int_div_const(s: &Sp, v: mir::ValId) -> Option<(mir::ValId, i64)> {
    if rep(s, v) != Rep::F64 {
        return None;
    }
    let def = |x: mir::ValId| s.m.blocks.iter().flat_map(|b| b.insts.iter()).find(|j| j.dst == x).map(|j| &j.op);
    let Some(Op::Bin(BinOp::Div, a, b)) = def(v) else { return None };
    let Some(Op::Const(mir::Const::Num(c))) = def(*b) else { return None };
    let ok = c.fract() == 0.0 && c.abs() >= 1.0 && c.abs() <= 9007199254740992.0 && matches!(rep(s, *a), Rep::I32 | Rep::I64);
    ok.then_some((*a, *c as i64))
}

fn to_i32(s: &mut Sp, v: mir::ValId) -> LVal {
    let r = rep(s, v);
    let l = s.map[v as usize];
    if super::predict::pspec::mode().int
        && let Some((a, c)) = int_div_const(s, v)
    {
        let x = to_rep(s, a, LTy::I64);
        return push(s, LTy::I32, OOp::Raw(format!("(int32_t)($0 / INT64_C({c}))"), vec![x], true));
    }
    // look through Conv(I32|I64 -> F64) and ConstF64 so integers/constants don't call tsn2_toi32
    if s.ty_of(l) == LTy::F64 {
        let def = s.out.blocks.iter().flat_map(|b| b.insts.iter()).find(|x| x.dst == l).map(|x| x.op.clone());
        match def {
            Some(LOp::Opt(OOp::Conv(src_ty @ (LTy::I32 | LTy::I64), LTy::F64, a))) => {
                return if src_ty == LTy::I32 { a } else { push(s, LTy::I32, OOp::ToI32(LTy::I64, a)) };
            }
            Some(LOp::ConstF64(x)) if x.is_finite() && x.abs() < 4503599627370496.0 => {
                let k = (x.trunc() as i64) as i32;
                return push(s, LTy::I32, OOp::ConstI32(k));
            }
            _ => {}
        }
    }
    match (s.ty_of(l), r) {
        (LTy::I32, _) => l,
        (LTy::V, Rep::I32) => to_rep(s, v, LTy::I32),
        (LTy::V, Rep::I64 | Rep::F64) => {
            let x = to_rep(s, v, rep_lty(r));
            let t = s.ty_of(x);
            push(s, LTy::I32, OOp::ToI32(t, x))
        }
        (LTy::V, _) => {
            let x = s.push(LTy::F64, LOp::ToNumMixV(l)); // ToNumber; a BigInt: the other operand is a Number
            push(s, LTy::I32, OOp::ToI32(LTy::F64, x))
        }
        (t, _) => {
            let x = if t == LTy::Bool { s.conv(l, LTy::F64) } else { l };
            let tt = s.ty_of(x);
            push(s, LTy::I32, OOp::ToI32(tt, x))
        }
    }
}

fn bin(s: &mut Sp, dst: mir::ValId, op: BinOp, a: mir::ValId, b: mir::ValId) -> bool {
    use BinOp::*;
    // `s[i] === "c"` (IPred::StrElemEq): the code unit compared, no one-unit string
    if matches!(op, StrictEq | StrictNe) {
        let (e, c) = if s.pred.insts.get(&a) == Some(&IPred::StrElemEq) { (a, b) } else { (b, a) };
        if s.pred.insts.get(&e) == Some(&IPred::StrElemEq)
            && let Some(u) = super::predict::pspec::unit_const(s.m, c)
            && let Some(Op::GetElem(o, k)) = s.m.blocks.iter().flat_map(|bl| bl.insts.iter()).find(|j| j.dst == e).map(|j| j.op.clone())
        {
            let ov = s.to(o, LTy::V);
            let x = to_rep(s, k, LTy::F64);
            let not = if op == StrictNe { "!" } else { "" };
            let l = push(s, LTy::Bool, OOp::Raw(format!("({not}tsn2p_strelem_is($0, $1, {u}))"), vec![ov, x], false));
            set(s, dst, l);
            return true;
        }
    }
    let (ra, rb, rd) = (rep(s, a), rep(s, b), rep(s, dst));
    let dt = rep_lty(rd);
    let l = match op {
        Lt | Le | Gt | Ge | StrictEq | StrictNe | LooseEq | LooseNe if numeric(ra) && numeric(rb) => {
            if is_int(rep_lty(ra)) && is_int(rep_lty(rb)) {
                let x = to_rep(s, a, LTy::I64);
                let y = to_rep(s, b, LTy::I64);
                push(s, LTy::Bool, OOp::IntCmp(op, x, y))
            } else {
                let x = to_rep(s, a, LTy::F64);
                let y = to_rep(s, b, LTy::F64);
                s.push(LTy::Bool, LOp::F64Cmp(op, x, y))
            }
        }
        StrictEq | StrictNe if (numeric(ra) && rb == Rep::V) || (ra == Rep::V && numeric(rb)) => {
            let (v, x) = if ra == Rep::V { (a, b) } else { (b, a) };
            let vl = s.to(v, LTy::V);
            let xl = to_rep(s, x, LTy::F64);
            push(s, LTy::Bool, OOp::StrictEqNum(op == StrictEq, vl, xl))
        }
        StrictEq | StrictNe | LooseEq | LooseNe if ra == Rep::Bool && rb == Rep::Bool => {
            let x = to_rep(s, a, LTy::Bool);
            let y = to_rep(s, b, LTy::Bool);
            s.push(LTy::Bool, LOp::BoolEq(matches!(op, StrictEq | LooseEq), x, y))
        }
        Add | Sub | Mul | Mod if is_int(dt) => {
            let x = to_rep(s, a, LTy::I64);
            let y = to_rep(s, b, LTy::I64);
            push(s, LTy::I64, OOp::IntBin(op, x, y))
        }
        Add if numeric(ra) && numeric(rb) => {
            let x = to_rep(s, a, LTy::F64);
            let y = to_rep(s, b, LTy::F64);
            s.push(LTy::F64, LOp::F64Bin(Add, x, y))
        }
        Sub | Mul | Div | Mod | Exp if numeric(ra) || numeric(rb) => {
            // (next to a Number, a BigInt is a TypeError: mixing types)
            let mut num = |v: mir::ValId| {
                let l = s.map[v as usize];
                if s.ty_of(l) == LTy::V && !numeric(rep(s, v)) { s.push(LTy::F64, LOp::ToNumMixV(l)) } else { to_rep(s, v, LTy::F64) }
            };
            let x = num(a);
            let y = num(b);
            s.push(LTy::F64, LOp::F64Bin(op, x, y))
        }
        // (>>> of two values that may both be BigInts: the generic operator, for its error)
        BitAnd | BitOr | BitXor | Shl | Shr | UShr if is_int(dt) && !(op == UShr && !numeric(ra) && !numeric(rb) && ra != Rep::Bool && rb != Rep::Bool) => {
            let x = to_i32(s, a);
            let y = to_i32(s, b);
            let t = if op == UShr { LTy::I64 } else { LTy::I32 };
            push(s, t, OOp::BitBin(op, x, y))
        }
        _ => return false,
    };
    set(s, dst, l);
    true
}

/// String natives with a typed C function (rt/tsn2_strfn.h): its name, result type, what each argument is (`i`: a
/// number, `v`: any primitive) and the arguments' defaults in C.
pub(crate) const STR_TYPED: &[(&str, &str, LTy, &str, &[&str])] = &[
    ("tsn2_strp_slice", "tsn2p_slice", LTy::V, "ii", &["0", "INT64_MAX"]),
    ("tsn2_strp_substring", "tsn2p_substring", LTy::V, "ii", &["0", "INT64_MAX"]),
    ("tsn2_strp_charat", "tsn2p_charat", LTy::V, "i", &["0"]),
    // (IPred::StrElem, not a native: the key is passed as a double, not ToIntegerOrInfinity'd)
    ("", "tsn2p_strelem", LTy::V, "d", &["0"]),
    ("tsn2_strp_indexof", "tsn2p_indexof", LTy::I64, "vi", &["TSN2_UNDEF", "0"]),
    ("tsn2_strp_includes", "tsn2p_includes", LTy::Bool, "vi", &["TSN2_UNDEF", "0"]),
    ("tsn2_strp_startswith", "tsn2p_startswith", LTy::Bool, "vi", &["TSN2_UNDEF", "0"]),
    ("tsn2_strp_endswith", "tsn2p_endswith", LTy::Bool, "vi", &["TSN2_UNDEF", "INT64_MAX"]),
];
/// The typed function for this call of native `f`: every number argument has an unboxed representation.
fn str_typed(s: &Sp, f: &str, args: &[mir::ValId]) -> Option<(&'static str, LTy, &'static str)> {
    let (_, cf, ret, kinds, _) = STR_TYPED.iter().find(|r| r.0 == f)?;
    let ok = args.len() <= kinds.len() && args.iter().zip(kinds.bytes()).all(|(&x, k)| k == b'v' || numeric(rep(s, x)));
    ok.then_some((*cf, *ret, *kinds))
}

fn to_num_prim(s: &mut Sp, v: mir::ValId) -> LVal {
    let l = s.map[v as usize];
    if s.ty_of(l) == LTy::V {
        return push(s, LTy::F64, OOp::ToNumPrim(l));
    }
    s.to(v, LTy::F64)
}

/// A direct call (CallDirect, or a [[Call]] predicted Direct) of a function the predictions proved never to throw.
pub(crate) fn nothrow_call(s: &Sp, i: &mir::Inst) -> bool {
    match (&i.op, s.pred.insts.get(&i.dst)) {
        (Op::CallDirect(d, _), _) | (Op::Call(..), Some(IPred::Direct(d))) => s.pred.nothrow_calls.contains(d),
        _ => false,
    }
}

/// LIR operations that never throw (no pending-exception check after a MIR instruction whose whole expansion is these:
/// lir_exc.rs mark_exc). Conversions between unboxed representations, unboxed arithmetic within the range proofs,
/// constants, locals, proven slot / length accesses.
pub(super) fn cannot_throw(op: &LOp) -> bool {
    match op {
        LOp::ConstF64(_) | LOp::ConstBool(_) | LOp::ConstUndef | LOp::ConstNull | LOp::ConstStr(_) | LOp::Param(_) => true,
        LOp::BoxF64(_) | LOp::BoxBool(_) | LOp::BoolToF64(_) | LOp::TruthyV(_) | LOp::TruthyF64(_) => true,
        LOp::F64Bin(..) | LOp::F64Cmp(..) | LOp::F64Neg(_) | LOp::BoolNot(_) | LOp::BoolEq(..) => true,
        LOp::Opt(OOp::StrFn("tsn2p_slice" | "tsn2p_substring" | "tsn2p_charat", ..)) => true,
        LOp::Opt(o) => matches!(
            o,
            OOp::ConstI32(_) | OOp::Unbox(..) | OOp::Conv(..) | OOp::IntBin(..) | OOp::BitBin(..) | OOp::IntNeg(_) | OOp::IntCmp(..) | OOp::ToNumPrim(_) | OOp::StrCharCode(..) | OOp::MathFn(..) | OOp::MathFn2(..)
                | OOp::ToI32(LTy::F64 | LTy::I32 | LTy::I64 | LTy::Bool, _) | OOp::StrictEqNum(..) | OOp::TypeofIs(..)
                | OOp::LoadSlot(..) | OOp::StoreSlot(..) | OOp::ArrLen(_) | OOp::TaLen(_) | OOp::StrLen(_) | OOp::LocalGet(_) | OOp::LocalSet(..)
                | OOp::InstGet { proven: true, .. } | OOp::InstSet { proven: true, .. } | OOp::InstDef { proven: true, named: false, .. } | OOp::MethodChk(..) | OOp::Trap(..) | OOp::Raw(_, _, true)
        ),
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// C emission of the specialized operations (called by emit_c)

fn ctyname(t: LTy) -> &'static str {
    match t {
        LTy::F64 => "double",
        LTy::Bool => "bool",
        LTy::V => "TsnV",
        LTy::Cell => "TsnV *",
        LTy::I32 => "int32_t",
        LTy::I64 => "int64_t",
    }
}

/// Whether the operation may allocate on the GC heap (and so collect and move young blocks): direct calls, and the generic
/// paths behind guards and array accesses (getters / setters run code, arrays grow).
pub fn is_gc_point(op: &OOp) -> bool {
    matches!(op, OOp::SmallSetNew(..) | OOp::SmallSetAdd(..) | OOp::SmallSetHas(..) | OOp::MethodChkN(..) | OOp::IterHere(..) | OOp::IterHereKV(..) | OOp::Cat(_) | OOp::CatPart(..) | OOp::TaGet(..) | OOp::TaSet(..) | OOp::DvGet { .. } | OOp::TyDebug(..) | OOp::TyChk(..) | OOp::PrivGet(..) | OOp::PrivSet(..) | OOp::LitTree(_) | OOp::CallMaybe { .. } | OOp::CallG { .. } | OOp::GetGuard(..) | OOp::SetGuard(..) | OOp::ArrGet(..) | OOp::ArrSet(..) | OOp::ArrGetD(..) | OOp::ArrGetShr(..) | OOp::ArrGetDN(..) | OOp::ArrGetIN(..) | OOp::ArrGetFN(..) | OOp::ArrSetD(..) | OOp::ArrGetV(..) | OOp::ArrSetV(..) | OOp::ArrIter { .. } | OOp::ArrPush(..) | OOp::ArrGetF(..) | OOp::ArrSetF(..) | OOp::ArrPushF(..) | OOp::NewArrF(_) | OOp::NewLit(..) | OOp::NewInst { .. } | OOp::InstGet { proven: false, .. } | OOp::InstSet { proven: false, .. } | OOp::InstDef { proven: false, .. } | OOp::InstDef { named: true, .. } | OOp::GetM(..) | OOp::LoadM(..) | OOp::CallM(..) | OOp::BorrowSet(..) | OOp::CallMD(..) | OOp::CallMF(..) | OOp::CallMDF(..) | OOp::CallNative(..) | OOp::CallNativeS(..) | OOp::StartsWithCat(..) | OOp::StartsWithCatM(..) | OOp::CallNativeSM(..) | OOp::StrFn(..) | OOp::Call { .. } | OOp::StrCharCode(..))
}

/// The LIR values the operation reads (locals are not LIR values: emit_gc keeps tagged locals in the frame).
pub fn operands(op: &OOp) -> Vec<LVal> {
    match op {
        OOp::Unbox(_, a) | OOp::Conv(_, _, a) | OOp::ToI32(_, a) | OOp::IntNeg(a) | OOp::LoadSlot(a, _, _) | OOp::GetGuard(_, a, _, _) | OOp::ArrLen(a) | OOp::TaLen(a) | OOp::StrLen(a) | OOp::LocalSet(_, a) | OOp::ToNumPrim(a) | OOp::MathFn(_, a) => vec![*a],
        OOp::IntBin(_, a, b) | OOp::BitBin(_, a, b) | OOp::IntCmp(_, a, b) | OOp::StoreSlot(a, _, _, b) | OOp::SetGuard(_, a, _, _, b) | OOp::ArrGet(a, b, _) | OOp::ArrGetD(a, b, _) | OOp::ArrGetShr(a, b) | OOp::ArrGetDN(a, b, _) | OOp::ArrGetIN(a, b, _) | OOp::ArrGetV(a, b, _) | OOp::ArrPush(a, b) | OOp::ArrGetF(a, b) | OOp::ArrGetFN(a, b) | OOp::ArrPushF(a, b) | OOp::StrCharCode(a, b) | OOp::MathFn2(_, a, b) => vec![*a, *b],
        OOp::TaGet(a, b, ..) => vec![*a, *b],
        OOp::DvGet { o, off, le_val, .. } => [*o, *off].into_iter().chain(le_val.iter().copied()).collect(),
        OOp::ArrSet(a, b, c, _) | OOp::TaSet(a, b, c, _) | OOp::ArrSetD(a, b, c, _) | OOp::ArrSetV(a, b, c, _) | OOp::ArrSetF(a, b, c) => vec![*a, *b, *c],
        OOp::SmallSetNew(_) => vec![],
        OOp::SmallSetAdd(_, v) | OOp::SmallSetHas(_, v) => vec![*v],
        OOp::GetterStk(_, v, _) => vec![*v],
        OOp::NewArrF(vs) | OOp::NewLit(_, _, vs, _, _) | OOp::NewArrStk(vs, _, _) => vs.clone(),
        OOp::CallMaybe { f, this, args, .. } => std::iter::once(*f).chain(this.iter().copied()).chain(args.iter().copied()).collect(),
        OOp::CallG { f, this, args, va, .. } => [*f, *this].into_iter().chain(args.iter().copied()).chain(va.iter().copied()).collect(),
        OOp::Call { env, this, args, .. } => env.iter().chain(this.iter()).chain(args.iter()).copied().collect(),
        OOp::NewInst { ctor, args, .. } => std::iter::once(*ctor).chain(args.iter().copied()).collect(),
        OOp::InstGet { o, .. } => vec![*o],
        OOp::GetM(_, o, _) | OOp::LoadM(_, o, _, _) => vec![*o],
        OOp::PrivGet(_, o, n) => vec![*o, *n],
        OOp::PrivSet(_, o, n, v) => vec![*o, *n, *v],
        OOp::StrictEqNum(_, v, x) => vec![*v, *x],
        OOp::TypeofIs(_, _, v) | OOp::IterHere(_, _, v) | OOp::IterHereKV(_, v, _) | OOp::CatPart(_, v) => vec![*v],
        OOp::Cat(vs) => vs.clone(),
        OOp::StartsWithCatM(m, o, _, [x, y]) => vec![*m, *o, *x, *y],
        OOp::StartsWithCat(_, o, [x, y]) => vec![*o, *x, *y],
        OOp::MethodChk(o, _, _) | OOp::MethodChkN(o, _, _) => vec![*o],
        OOp::ConstI32(_) | OOp::Trap(..) | OOp::LitTree(_) => vec![],
        OOp::StrFn(_, _, o, args) => std::iter::once(*o).chain(args.iter().map(|a| a.1)).collect(),
        OOp::TyDebug(v, _) | OOp::TyChk(_, v, _) => vec![*v],
        OOp::BorrowSet(_, o, _, _, a, b) => vec![*o, *a, *b],
        OOp::CallM(_, o, _, args) | OOp::CallNative(_, o, args) | OOp::CallNativeS(_, _, o, _, args) => std::iter::once(*o).chain(args.iter().copied()).collect(),
        OOp::CallNativeSM(_, m, o, _, args) => [*m, *o].into_iter().chain(args.iter().copied()).collect(),
        OOp::CallMF(f, o, _, args) => [*f, *o].into_iter().chain(args.iter().copied()).collect(),
        OOp::CallMDF(f, o, _, _, args, va, _) => [*f, *o].into_iter().chain(args.iter().copied()).chain(va.iter().copied()).collect(),
        OOp::CallMD(_, o, _, _, args, va, _) => std::iter::once(*o).chain(args.iter().copied()).chain(va.iter().copied()).collect(),
        OOp::InstSet { o, v, .. } => vec![*o, *v],
        OOp::InstDef { o, kv, v, .. } => vec![*o, *kv, *v],
        OOp::LocalGet(_) => vec![],
        OOp::Raw(_, xs, _) => xs.clone(),
        OOp::ArrIter { arr, cb, init, .. } => {
            let mut v = vec![*arr, *cb];
            v.extend(init.iter().copied());
            v
        }
    }
}

/// C text of the operation; `val` names a LIR value, `local` a scalar-replacement local. The bool: a statement (no value).
#[allow(clippy::too_many_arguments)]
pub fn emit(op: &OOp, val: &dyn Fn(LVal) -> String, local: &dyn Fn(u32) -> String, site: &dyn Fn(u32) -> String, kname: &dyn Fn(u32) -> String, kstr: &dyn Fn(u32) -> String, fname: &dyn Fn(DeclId) -> String, needs_wb: &dyn Fn(LVal) -> bool, is_num: &dyn Fn(LVal) -> bool) -> (String, bool) {
    use BinOp::*;
    let e = match op {
        OOp::Unbox(t, a) => {
            let a = val(*a);
            match t {
                LTy::F64 => format!("TSN2_UNBOX_F64({a})"),
                LTy::I32 => format!("(int32_t)TSN2_UNBOX_F64({a})"),
                LTy::I64 => format!("(int64_t)TSN2_UNBOX_F64({a})"),
                LTy::Bool => format!("TSN2_UNBOX_BOOL({a})"),
                _ => unreachable!(),
            }
        }
        OOp::Conv(from, to, a) => {
            let a = val(*a);
            match (from, to) {
                (LTy::Bool, LTy::I32 | LTy::I64 | LTy::F64) => format!("({}){a}", ctyname(*to)),
                (LTy::I32 | LTy::I64, LTy::Bool) => format!("({a} != 0)"),
                (LTy::F64, LTy::Bool) => format!("({a} != 0 && {a} == {a})"),
                _ => format!("({}){a}", ctyname(*to)),
            }
        }
        OOp::IntBin(op, a, b) => {
            let (a, b) = (val(*a), val(*b));
            match op {
                Add => format!("{a} + {b}"),
                Sub => format!("{a} - {b}"),
                Mul => format!("{a} * {b}"),
                Mod => format!("{a} % {b}"),
                _ => unreachable!(),
            }
        }
        OOp::BitBin(op, a, b) => {
            let (a, b) = (val(*a), val(*b));
            match op {
                BitAnd => format!("{a} & {b}"),
                BitOr => format!("{a} | {b}"),
                BitXor => format!("{a} ^ {b}"),
                Shl => format!("(int32_t)((uint32_t){a} << ({b} & 31))"),
                Shr => format!("{a} >> ({b} & 31)"),
                UShr => format!("(int64_t)((uint32_t){a} >> ({b} & 31))"),
                _ => unreachable!(),
            }
        }
        OOp::ToI32(t, a) => {
            let a = val(*a);
            match t {
                LTy::I64 => format!("(int32_t)(uint32_t){a}"),
                LTy::F64 => format!("tsn2_toi32({a})"),
                LTy::I32 => a,
                _ => unreachable!(),
            }
        }
        OOp::IntNeg(a) => format!("-{}", val(*a)),
        OOp::IntCmp(op, a, b) => {
            let o = match op {
                Lt => "<",
                Le => "<=",
                Gt => ">",
                Ge => ">=",
                StrictEq | LooseEq => "==",
                StrictNe | LooseNe => "!=",
                _ => unreachable!(),
            };
            format!("{} {o} {}", val(*a), val(*b))
        }
        OOp::LoadSlot(o, n, sh) => format!("TSN2_LOAD_SLOT({}, {n}, {})", val(*o), sh.cname()),
        // the slot store carries the card barrier only when the stored value may be a heap pointer
        OOp::StoreSlot(o, n, sh, v) => {
            let st = if needs_wb(*v) { "TSN2_STORE_SLOT" } else { "TSN2_STORE_SLOT_NOWB" };
            return (format!("{st}({}, {n}, {}, {})", val(*o), sh.cname(), val(*v)), true);
        }
        // no shape (emit_c_cold.rs `Cold::inst`, where no loop runs it): the runtime's out-of-line get
        OOp::GetGuard(site_n, o, k, list) if list.is_empty() => format!("tsn2_get_o({}, {}, &ic{})", val(*o), kname(*k), site(*site_n)),
        OOp::SetGuard(site_n, o, k, list, v) if list.is_empty() => return (format!("tsn2_set{}_o({}, {}, {}, &ic{})", if needs_wb(*v) { "_wb" } else { "" }, val(*o), kname(*k), val(*v), site(*site_n)), true),
        OOp::GetGuard(site_n, o, k, list) => {
            let mut c = format!("({{ TsnV o_ = {}; TsnHC2 *h_ = tsn2_isobj(o_) ? tsn2_o(o_)->hc : TSN2_NO_HC; ", val(*o));
            for (sh, slot) in list {
                // the class's cached pointer (emit_c_consts.rs): still null before the literal first ran, when no object has it
                // (so a receiver that is no object compares as TSN2_NO_HC, never as NULL)
                c.push_str(&format!("h_ == v{} ? tsn2_o(o_)->s[{slot}] : ", sh.cname()));
            }
            c.push_str(&format!("tsn2_get(o_, {}, &ic{}); }})", kname(*k), site(*site_n)));
            c
        }
        OOp::SetGuard(site_n, o, k, list, v) => {
            let st = if needs_wb(*v) { "TSN2_STORE_SLOT" } else { "TSN2_STORE_SLOT_NOWB" };
            let set = if needs_wb(*v) { "_wb" } else if is_num(*v) { "n" } else { "" };
            let v = val(*v);
            let mut c = format!("{{ TsnV o_ = {}; TsnHC2 *h_ = tsn2_isobj(o_) ? tsn2_o(o_)->hc : TSN2_NO_HC; ", val(*o));
            for (sh, slot) in list {
                c.push_str(&format!("if (h_ == v{}) {st}(o_, {slot}, h_, {v}); else ", sh.cname()));
            }
            c.push_str(&format!("tsn2_set{set}(o_, {}, {v}, &ic{}); }}", kname(*k), site(*site_n)));
            return (c, true);
        }
        OOp::ArrLen(o) => format!("(int64_t)TSN2_PARR({})->len", val(*o)),
        OOp::TaLen(o) => format!("(int64_t)tsn2_ta({})->len", val(*o)),
        OOp::StrLen(o) => format!("TSN2_PSTRLEN({})", val(*o)),
        OOp::ConstI32(k) => format!("INT32_C({k})"),
        OOp::Raw(t, xs, _) => super::acccount::raw_text(t, val, xs),
        OOp::ArrGet(o, k, c) => format!("tsn2p_arr_geti{}({}, {})", if *c { "c" } else { "" }, val(*o), val(*k)),
        OOp::ArrSet(o, k, v, c) => return (format!("tsn2p_arr_seti{}({}, {}, {})", if *c { "c" } else { "" }, val(*o), val(*k), val(*v)), true),
        OOp::ArrGetD(o, k, c) => format!("tsn2p_arr_getd{}({}, {})", if *c { "c" } else { "" }, val(*o), val(*k)),
        OOp::ArrGetShr(o, k) => format!("tsn2p_shr_getd({}, {})", val(*o), val(*k)),
        OOp::ArrGetDN(o, k, c) => format!("tsn2p_arr_getdn{}({}, {})", if *c { "c" } else { "" }, val(*o), val(*k)),
        OOp::ArrGetIN(o, k, c) => format!("tsn2p_arr_getin{}({}, {})", if *c { "c" } else { "" }, val(*o), val(*k)),
        OOp::ArrGetFN(o, k) => format!("tsn2p_arr_getfn({}, {})", val(*o), val(*k)),
        OOp::ArrGetV(o, k, c) => format!("tsn2p_arr_getv{}({}, {})", if *c { "c" } else { "" }, val(*o), val(*k)),
        OOp::ArrSetV(o, k, v, c) => return (format!("tsn2p_arr_setv{}({}, {}, {})", if *c { "c" } else { "" }, val(*o), val(*k), val(*v)), true),
        OOp::ArrSetD(o, k, v, c) => return (format!("tsn2p_arr_setd{}({}, {}, {})", if *c { "c" } else { "" }, val(*o), val(*k), val(*v)), true),
        OOp::ArrPush(o, v) => format!("tsn2p_arr_push1({}, {})", val(*o), val(*v)),
        OOp::TaGet(o, k, ek, n) => format!("tsn2p_ta_get{}({}, {}, {ek})", ["", "n", "i32", "w"][*n as usize], val(*o), val(*k)),
        OOp::TaSet(o, k, v, ek) => return (format!("tsn2p_ta_set({}, {}, {}, {ek})", val(*o), val(*k), val(*v)), true),
        OOp::DvGet { site: n, o, off, off_ty, ek, le, le_val, key, ret } => {
            let es: u32 = match *ek { 0 | 1 => 1, 3 | 4 => 2, 5 | 6 | 7 => 4, _ => 8 };
            let rty = match *ret { LTy::I32 => "int32_t", LTy::I64 => "int64_t", LTy::F64 => "double", _ => "TsnV" };
            let ov = val(*o);
            let offv = val(*off);
            let (j_init, j_ok, off_box) = match *off_ty {
                LTy::I64 | LTy::I32 => (format!("int64_t j_ = (int64_t){offv};"), String::new(), format!("tsn2_numr((double){offv})")),
                LTy::F64 => ("int64_t j_;".to_string(), format!("tsn2p_index_of({offv}, &j_) && "), format!("tsn2_numr({offv})")),
                _ => ("int64_t j_;".to_string(), format!("tsn2_isnum({offv}) && tsn2p_index_of(tsn2_d({offv}), &j_) && "), offv.clone()),
            };
            let (le_c, le_box, argc) = match (*le, *le_val) {
                (Some(0), _) => ("false".to_string(), "TSN2_FALSE".to_string(), 1),
                (Some(1), _) => ("false".to_string(), "TSN2_FALSE".to_string(), 2),
                (Some(2), _) => ("true".to_string(), "TSN2_TRUE".to_string(), 2),
                (Some(3), _) => ("false".to_string(), "TSN2_UNDEF".to_string(), 2),
                (_, Some(lv)) => {
                    let s = val(lv);
                    (format!("tsn2_truthy({s})"), s, 2)
                }
                _ => ("false".to_string(), "TSN2_FALSE".to_string(), 1),
            };
            let rd = match *ret {
                LTy::I32 => format!("tsn2p_dvli32(tsn2_ta_ptr(t_), j_, {ek}, {le_c})"),
                LTy::I64 => format!("tsn2p_dvli(tsn2_ta_ptr(t_), j_, {ek}, {le_c})"),
                LTy::F64 => format!("tsn2p_dvld(tsn2_ta_ptr(t_), j_, {ek}, {le_c})"),
                _ => format!("tsn2_numr(tsn2p_dvld(tsn2_ta_ptr(t_), j_, {ek}, {le_c}))"),
            };
            let conv = |x: &str| match *ret {
                LTy::I32 => format!("tsn2_toi32(tsn2_tonum({x}))"),
                LTy::I64 => format!("(int64_t)tsn2_tonum({x})"),
                LTy::F64 => format!("tsn2_tonum({x})"),
                _ => x.to_string(),
            };
            let call_args = if argc == 1 { format!("1, (const TsnV[]){{{off_box}}}") } else { format!("2, (const TsnV[]){{{off_box}, {le_box}}}") };
            let fb1 = conv(&format!("__tsn2_dv_get(o_, {off_box}, tsn2_num({ek}), {le_box})"));
            let fb2 = conv(&format!("tsn2p_callm(o_, {}, &pic{}, {call_args})", kname(*key), site(*n)));
            format!("({{ TsnV o_ = {ov}; {rty} r_; if (__builtin_expect(tsn2_isdv0(o_), 1)) {{ TsnTA2 *t_ = tsn2_ta(o_); {j_init} if (__builtin_expect({j_ok}t_->len >= {es} && (uint64_t)j_ <= t_->len - {es}, 1)) r_ = {rd}; else r_ = {fb1}; }} else r_ = {fb2}; r_; }})")
        }
        OOp::ArrGetF(o, k) => format!("tsn2p_arr_getf({}, {})", val(*o), val(*k)),
        OOp::ArrSetF(o, k, v) => return (format!("tsn2p_arr_setf({}, {}, {})", val(*o), val(*k), val(*v)), true),
        OOp::ArrPushF(o, v) => format!("tsn2p_arr_pushf({}, {})", val(*o), val(*v)),
        OOp::GetterStk(g, v, n) => format!("tsn2_getter_stk(sk{n}, {}, {}, {})", super::emit_c::ename(*g), super::emit_c::nmname(*g), val(*v)),
        OOp::NewArrStk(vs, n, cap) => {
            if vs.is_empty() {
                format!("tsn2_new_arr_stk(sk{n}, {cap}, 0, NULL)")
            } else {
                let a: Vec<String> = vs.iter().map(|x| val(*x)).collect();
                format!("tsn2_new_arr_stk(sk{n}, {cap}, {}, (const TsnV[]){{{}}})", vs.len(), a.join(", "))
            }
        }
        OOp::NewArrF(vs) => {
            if vs.is_empty() {
                "tsn2p_new_arr_f64(0, NULL)".to_string()
            } else {
                let a: Vec<String> = vs.iter().map(|x| val(*x)).collect();
                format!("tsn2p_new_arr_f64({}, (const double[]){{{}}})", vs.len(), a.join(", "))
            }
        }
        OOp::NewLit(sh, slots, vs, Some(n), _) => {
            // on the stack (rt/tsn2_stk.h): the function's buffer sk<n>, header and class set, every slot stored
            let st: String = slots.iter().zip(vs).map(|(k, x)| format!("o_->s[{k}] = {}; ", val(*x))).collect();
            format!("({{ TsnObj2 *o_ = TSN2_STK_OBJ(sk{n}, tsn2p_lit_stk({}, {}), {}); {st}tsn2_ov(o_); }})", sh.cname(), sh.cap, sh.cap)
        }
        OOp::NewLit(sh, slots, vs, None, far) => {
            // tsn2_gc.h: the slots are stored before anything that may allocate or call (here: in the same expression).
            // Every slot 0 .. cap-1 is stored (cap = the key count; the LIR verifier checks the slots cover the class), so the
            // block need not be zeroed first (tsn2_alloc_obj_noinit; a class that grew by literal slack: zeroed, rt/tsn2_opt.h)
            let st: String = slots.iter().zip(vs).map(|(k, x)| format!("o_->s[{k}] = {}; ", val(*x))).collect();
            // (outside loops a 1-arg descriptor call, tsn2p_lit_alloc_sd: code size, REPORT-v2size §11 Option 3)
            if *far {
                format!("({{ TsnObj2 *o_ = tsn2p_lit_alloc_sd(&sd{}); {st}tsn2_ov(o_); }})", sh.cname())
            } else {
                format!("({{ TsnObj2 *o_ = tsn2p_lit_alloc({}, {}); {st}tsn2_ov(o_); }})", sh.cname(), sh.cap)
            }
        }
        OOp::LitTree(t) => super::lir_lit::emit(t, &|x| super::emit_c::sname(x)),
        OOp::NewInst { d, site: n, ctor, keys, args, text, kinds, stk, guard, .. } => {
            // the instance is a C local of the statement expression: the conservative stack scan keeps it while the
            // constructor runs; the constructor's own result is not the instance's (no object return: predict_class.rs)
            let c = val(*ctor);
            let ks: Vec<String> = keys.iter().map(|&k| kname(k)).collect();
            let kl = if ks.is_empty() { "NULL".to_string() } else { format!("(TsnStr2 *const[]){{{}}}", ks.join(", ")) };
            let kk = if kinds.is_empty() { "NULL".to_string() } else { format!("(const uint8_t[]){{{}}}", kinds.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(", ")) };
            let mut a = vec![format!("((TsnFn2 *)tsn2_o({c}))->env"), "o_".to_string(), c.clone()];
            a.extend(args.iter().map(|x| val(*x)));
            // (a callee that is not the class object, i.e. undefined before the class binding is initialized: the generic
            // construct throws its TypeError)
            let _ = n;
            format!(
                "(tsn2_isobj({c}) ? ({{ TsnV o_ = {}({c}, &{}, {}, {kl}, {kk}{}); if (!tsn2_pend) (void){}({}); o_; }}) : tsn2_construct({c}, 0, NULL, {c}, {}))",
                if *guard { "tsn2p_new_inst_g" } else if stk.is_some() { "tsn2p_new_inst_stk" } else { "tsn2p_new_inst" },
                if *guard { format!("{}, &{}", hci(*d), hge(*d)) } else { hci(*d) },
                ks.len(),
                stk.map(|(n, cap)| format!(", sk{n}, {cap}")).unwrap_or_default(),
                fname(*d),
                a.join(", "),
                kname(*text)
            )
        }
        OOp::GetM(n, o, k) if kstr(*k) == "length" => format!("tsn2p_get_len({}, {}, &pic{})", val(*o), kname(*k), site(*n)),
        OOp::GetM(n, o, k) if kstr(*k) == "byteLength" => format!("tsn2p_get_bytelen({}, {}, &pic{})", val(*o), kname(*k), site(*n)),
        OOp::GetM(n, o, k) => format!("tsn2p_getm({}, {}, &pic{})", val(*o), kname(*k), site(*n)),
        OOp::Trap(at, hit) => return (format!("{}(\"{}\");", if *hit { "tsn2p_unreach_hit" } else { "tsn2p_unreachable" }, at.replace('\\', "\\\\").replace('"', "\\\"")), true),
        OOp::TyDebug(v, c) => return (super::lir_typechk::debug_c(&val(*v), c), true),
        OOp::TyChk(..) => unreachable!("printed by emit_c.rs"),
        OOp::MethodChk(o, k, d) => return (format!("TSN2_PMETHOD({}, {}, {});", val(*o), kname(*k), fname(*d).replacen("f_", "e_", 1)), true),
        OOp::MethodChkN(o, k, d) => return (format!("TSN2_PMETHODN({}, {}, {});", val(*o), kname(*k), fname(*d).replacen("f_", "e_", 1)), true),
        OOp::Cat(vs) if vs.len() == 2 => format!("tsn2_cat2({}, {})", val(vs[0]), val(vs[1])),
        OOp::Cat(vs) if vs.len() == 1 => format!("tsn2_tostr({})", val(vs[0])),
        OOp::Cat(vs) if vs.is_empty() => "tsn2_sv(tsn2_str_empty())".into(),
        OOp::Cat(vs) => format!("tsn2_cat_n({}, (TsnV[]){{{}}})", vs.len(), vs.iter().map(|v| val(*v)).collect::<Vec<_>>().join(", ")),
        OOp::CatPart(t, v) => format!("{}({})", if *t { "tsn2_catstr" } else { "tsn2_catpart" }, val(*v)),
        OOp::SmallSetNew(n) => format!("tsn2_local_set_new(S_[{n}])"),
        OOp::SmallSetHas(n, v) => format!("tsn2_local_set_has(S_[{n}], {})", val(*v)),
        OOp::SmallSetAdd(n, v) => format!("tsn2_local_set_add(S_[{n}], {})", val(*v)),
        OOp::IterHere(n, f, v) => format!("{f}(&I_[{n}], {})", val(*v)),
        OOp::IterHereKV(n, v, k) => format!("({{ static TsnKVC2 kvc_ TSN2_ICSEC; tsn2_get_iterator_kv_at(&I_[{n}], KV_[{n}], {}, \"{k}\", &kvc_); }})", val(*v)),
        OOp::TypeofIs(eq, t, v) => format!("{}{t}({})", if *eq { "" } else { "!" }, val(*v)),
        OOp::StrictEqNum(eq, v, x) => format!("({}tsn2p_eqnum({}, {}))", if *eq { "" } else { "!" }, val(*v), val(*x)),
        OOp::StartsWithCatM(m, o, k, [x, y]) => format!("tsn2p_startswith_cat2_loaded({}, {}, {}, {}, {})", val(*m), val(*o), kname(*k), val(*x), val(*y)),
        OOp::StartsWithCat(Some((n, k)), o, [x, y]) => format!("tsn2p_startswith_cat2_maybe({}, {}, &pic{}, {}, {})", val(*o), kname(*k), site(*n), val(*x), val(*y)),
        OOp::StartsWithCat(None, o, [x, y]) => format!("tsn2p_startswith_cat2(TSN2_PSTRN({}), {}, {})", val(*o), val(*x), val(*y)),
        OOp::StrFn(f, _, o, args) => {
            let d = STR_TYPED.iter().find(|r| r.1 == *f).unwrap().4;
            let mut a: Vec<String> = args.iter().map(|&(t, x)| if t == LTy::F64 && *f != "tsn2p_strelem" { format!("tsn2p_ti({})", val(x)) } else { val(x) }).collect();
            a.extend(d[args.len()..].iter().map(|x| x.to_string()));
            format!("{f}(TSN2_PSTRN({}), {})", val(*o), a.join(", "))
        }
        // (charCodeAt on a receiver that may be a string: String.prototype.charCodeAt fixed (pinned), so a string with a number
        // index reads its code unit inline; anything else as tsn2p_callm_cca)
        OOp::CallNativeS(n, f, o, k, args) if *f == "tsn2_strp_charcodeat" && args.len() == 1 => format!("tsn2p_cca_maybe({}, {}, &pic{}, {})", val(*o), kname(*k), site(*n), val(args[0])),
        OOp::CallNativeS(n, f, o, k, args) if *f == "tsn2_strp_slice" && args.len() == 2 => format!("tsn2p_slice_maybe({}, {}, &pic{}, {}, {})", val(*o), kname(*k), site(*n), val(args[0]), val(args[1])),
        OOp::CallNativeS(n, f, o, k, args) if *f == "tsn2_arr_push" && args.len() == 1 => format!("tsn2p_push1_maybe({}, {}, &pic{}, {})", val(*o), kname(*k), site(*n), val(args[0])),
        OOp::CallNativeS(n, f, o, k, args) if *f == "tsn2_arr_pop" && args.is_empty() => format!("tsn2p_pop0_maybe({}, {}, &pic{})", val(*o), kname(*k), site(*n)),
        OOp::CallNativeS(n, f, o, k, args) if f.starts_with("tsn2_collm_") => {
            format!("tsn2p_cm_{}({}, {}, &pic{}, {})", &f[11..], val(*o), kname(*k), site(*n), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", "))
        }
        // (`+x`: rx_direct)
        OOp::CallNativeS(n, f, o, k, args) if f.contains("+x") => {
            let (f, x) = f.split_once("+x").unwrap();
            let (g, c, h) = (i32::from(x.starts_with('g')), if x.starts_with('c') { "_c" } else { "" }, &x[1..]);
            let (f, u) = match f.strip_suffix("+u") {
                Some(f) => (f, 1),
                None => (f, 0),
            };
            let head = format!("{}, {}, &pic{}", val(*o), kname(*k), site(*n));
            match f {
                "tsn2_rep_test0" => format!("tsn2p_rx_test({head}, {}, rx_{h}, rx8_{h})", val(args[0])),
                "tsn2_rep_exec" => format!("tsn2p_rx_exec{c}({head}, {}, rx_{h}, rx8_{h})", val(args[0])),
                "tsn2_strp_match" => format!("tsn2p_rx_match{c}({head}, {}, rx_{h}, rx8_{h}, {u})", val(args[0])),
                _ => format!("tsn2p_rx_replace({f}, {head}, {}, {}, rx_{h}, rx8_{h}, {g}, {u})", val(args[0]), val(args[1])),
            }
        }
        OOp::CallNative(f, o, args) if f.contains("+x") => {
            let (f, x) = f.split_once("+x").unwrap();
            let (g, c, h) = (i32::from(x.starts_with('g')), if x.starts_with('c') { "_c" } else { "" }, &x[1..]);
            match f {
                "tsn2_strp_match" => format!("tsn2p_rxs_match{c}(TSN2_PSTRN({}), {}, rx_{h}, rx8_{h})", val(*o), val(args[0])),
                _ => format!("tsn2p_rxs_replace({f}, TSN2_PSTRN({}), {}, {}, rx_{h}, rx8_{h}, {g})", val(*o), val(args[0]), val(args[1])),
            }
        }
        OOp::CallNativeS(n, f, o, k, args) => {
            let a = if args.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", args.len(), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", ")) };
            // `+u`: the pattern is a site's shared literal (re_shared); a user method gets a fresh object (tsn2p_ns_stru)
            let (f, h) = match f.strip_suffix("+u") {
                Some(f) => (f, "stru"),
                None => (*f, native_test(f)["tsn2_is".len()..].trim_end_matches('0')),
            };
            format!("tsn2p_ns_{h}({f}, {}, {}, &pic{}, {a})", val(*o), kname(*k), site(*n))
        }
        // (Number(x) / Number.isInteger / isNaN / isFinite of a number argument: inline, the native for the rest)
        OOp::CallNative(f, o, args) if args.len() == 1 && NUM_FAST.iter().any(|(n, _)| n == f) => {
            // (the rest: Number.isX of a non-number is false; the others call the native through one small out-of-line
            // function, tsn2_native1, so a site is not larger than the plain call was (pi .text))
            let e = NUM_FAST.iter().find(|(n, _)| n == f).unwrap().1;
            let _ = o;
            let slow = if f.starts_with("tsn2_number_is") { "TSN2_FALSE".to_string() } else { format!("tsn2_native1({f}, a_)") };
            format!("({{ TsnV a_ = {}; tsn2_isnum(a_) ? ({{ double d_ = tsn2_d(a_); (void)d_; {e}; }}) : {slow}; }})", val(args[0]))
        }
        OOp::CallNative(f, o, args) => {
            let a = if args.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", args.len(), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", ")) };
            // (String.prototype's natives: the receiver is a proven string, checked under TSN2_VERIFY)
            if f.starts_with("tsn2_strp_") { format!("{f}(NULL, TSN2_PSTRN({}), {a})", val(*o)) } else { format!("{f}(NULL, {}, {a})", val(*o)) }
        }
        OOp::CallM(n, o, k, args) if args.len() == 1 && kstr(*k) == "fromCharCode" => format!("tsn2p_callm_fcc({}, {}, &pic{}, {})", val(*o), kname(*k), site(*n), val(args[0])),
        OOp::CallM(n, o, k, args) if args.len() == 2 && matches!(kstr(*k).as_str(), "substring" | "slice") => format!("tsn2p_callm_sub({}, {}, &pic{}, {}, {})", val(*o), kname(*k), site(*n), val(args[0]), val(args[1])),
        OOp::CallM(n, o, k, args) if matches!((kstr(*k).as_str(), args.len()), ("get" | "has" | "delete" | "add", 1) | ("set", 2)) => {
            let f = match kstr(*k).as_str() { "get" => "get", "has" => "has", "delete" => "del", "add" => "sadd", _ => "set" };
            format!("tsn2p_coll_{f}({}, {}, &pic{}, {})", val(*o), kname(*k), site(*n), args.iter().map(|a| val(*a)).collect::<Vec<_>>().join(", "))
        }
        OOp::CallM(n, o, k, args) if args.len() == 1 && kstr(*k) == "charCodeAt" => format!("tsn2p_callm_cca({}, {}, &pic{}, {})", val(*o), kname(*k), site(*n), val(args[0])),
        OOp::CallM(n, o, k, args) if matches!((kstr(*k).as_str(), args.len()), ("floor" | "ceil" | "round" | "abs" | "trunc" | "sign" | "clz32", 1) | ("max" | "min" | "imul", 2)) => {
            let a: String = args.iter().map(|&x| format!(", {}", val(x))).collect();
            format!("tsn2p_callm_{}({}, {}, &pic{}{a})", kstr(*k), val(*o), kname(*k), site(*n))
        }
        OOp::CallM(n, o, k, args) => {
            let a = if args.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", args.len(), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", ")) };
            format!("tsn2p_callm({}, {}, &pic{}, {a})", val(*o), kname(*k), site(*n))
        }
        OOp::BorrowSet(n, o, k, d, a, b) => {
            let (o, k, n, entry, a, b) = (val(*o), kname(*k), site(*n), super::emit_c::ename(*d), val(*a), val(*b));
            // Resolve once, even for accessors. On miss materialize before
            // calling arbitrary code. An exception skips both copy and call.
            format!("({{ TsnV o_ = {o}, f_ = tsn2p_getmp(o_, {k}, &pic{n}), r_ = TSN2_UNDEF; if (!tsn2_pend) {{ TsnV a_ = {a}; if (!tsn2p_isfnc(f_, {entry})) {{ TsnArr2 *p_ = (TsnArr2 *)tsn2_o(a_); a_ = tsn2_arr_slice_new(p_, 0, p_->len); }} r_ = tsn2p_callmf(f_, o_, {k}, 2, (const TsnV[]){{a_, {b}}}); }} r_; }})")
        }
        OOp::CallMD(n, o, k, d, args, va, ret) => {
            let all: Vec<String> = va.iter().map(|&x| val(x)).collect();
            let a = if all.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", all.len(), all.join(", ")) };
            let f = fname(*d);
            let dargs: String = args.iter().map(|&x| format!(", {}", val(x))).collect();
            let call = boxed(*ret, format!("{f}(((TsnFn2 *)tsn2_o(f_))->env, o_, TSN2_UNDEF{dargs})"));
            // (tsn2p_getmpd: inline in the straight-line code of a function a loop calls too, emit_c_cold.rs)
            let get = if crate::predict::conames_on() && std::env::var("TSN_V2_CONAMES_GETMPD").map_or(true, |v| v != "0") { "tsn2p_getmpd" } else { "tsn2p_getmp" };
            format!("({{ TsnV o_ = {}, f_ = {get}(o_, {}, &pic{}); tsn2p_isfnc(f_, e_{}) ? {call} : tsn2p_callmf(f_, o_, {}, {a}); }})", val(*o), kname(*k), site(*n), &f[2..], kname(*k))
        }
        OOp::PrivGet(n, o, k) => format!("tsn2p_priv_get({}, {}, &pic{})", val(*o), val(*k), site(*n)),
        OOp::PrivSet(n, o, k, v) => format!("tsn2p_priv_set({}, {}, {}, &pic{})", val(*o), val(*k), val(*v), site(*n)),
        OOp::LoadM(n, o, k, LoadMK::Test(t)) => format!("({{ TsnV o_ = {}; {t}(o_) ? TSN2_HOLE : tsn2p_loadm(o_, {}, &pic{}); }})", val(*o), kname(*k), site(*n)),
        OOp::LoadM(n, o, k, LoadMK::GetterField(d, field)) => format!("({{ static TsnGetter2 g_ TSN2_ICSEC; tsn2p_get_field({}, {}, &pic{}, e_{:016x}, {}, &g_); }})", val(*o), kname(*k), site(*n), d.0, kname(*field)),
        OOp::LoadM(n, o, k, LoadMK::Proto) => format!("tsn2p_getmp({}, {}, &pic{})", val(*o), kname(*k), site(*n)),
        OOp::LoadM(n, o, k, s) => format!("tsn2p_loadm{}({}, {}, &pic{})", if *s == LoadMK::Str { "_s" } else { "" }, val(*o), kname(*k), site(*n)),
        OOp::CallNativeSM(f, m, o, k, args) => {
            let a = if args.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", args.len(), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", ")) };
            let fast = if let Some(c) = f.strip_prefix("tsn2_collm_") {
                format!("tsn2p_cmd_{c}({}, {})", val(*o), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", "))
            } else {
                format!("{f}(NULL, {}, {a})", val(*o))
            };
            format!("({} == TSN2_HOLE ? {fast} : tsn2p_callmf({}, {}, {}, {a}))", val(*m), val(*m), val(*o), kname(*k))
        }
        OOp::CallMF(m, o, k, args) if args.len() == 2 && matches!(kstr(*k).as_str(), "substring" | "slice") => format!("tsn2p_callmf_sub({}, {}, {}, {}, {})", val(*m), val(*o), kname(*k), val(args[0]), val(args[1])),
        OOp::CallMF(m, o, k, args) if matches!((kstr(*k).as_str(), args.len()), ("floor" | "ceil" | "round" | "abs" | "trunc" | "sign" | "clz32", 1) | ("max" | "min" | "imul", 2)) => {
            let a: String = args.iter().map(|&x| format!(", {}", val(x))).collect();
            format!("tsn2p_callmf_{}({}, {}, {}{a})", kstr(*k), val(*m), val(*o), kname(*k))
        }
        OOp::CallMF(m, o, k, args) if args.len() == 1 && kstr(*k) == "charCodeAt" => format!("tsn2p_callmf_cca({}, {}, {}, {})", val(*m), val(*o), kname(*k), val(args[0])),
        OOp::CallMF(m, o, k, args) => {
            let a = if args.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", args.len(), args.iter().map(|&x| val(x)).collect::<Vec<_>>().join(", ")) };
            format!("tsn2p_callmf({}, {}, {}, {a})", val(*m), val(*o), kname(*k))
        }
        OOp::CallMDF(m, o, k, d, args, va, ret) => {
            let all: Vec<String> = va.iter().map(|&x| val(x)).collect();
            let a = if all.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", all.len(), all.join(", ")) };
            let f = fname(*d);
            let dargs: String = args.iter().map(|&x| format!(", {}", val(x))).collect();
            let call = boxed(*ret, format!("{f}(((TsnFn2 *)tsn2_o(f_))->env, o_, TSN2_UNDEF{dargs})"));
            format!("({{ TsnV o_ = {}, f_ = {}; tsn2p_isfnc(f_, e_{}) ? {call} : tsn2p_callmf(f_, o_, {}, {a}); }})", val(*o), val(*m), &f[2..], kname(*k))
        }
        OOp::InstGet { o, k, slot, proven: true, .. } => format!("TSN2_PINSTR(\"{slot}\", {}, {slot}, {})->s[{slot}]", val(*o), if *k == u32::MAX { "NULL".into() } else { kname(*k) }),
        OOp::InstSet { o, k, slot, v, proven: true, kind, .. } => {
            // (a kinded slot: a value of another kind takes the object out of the kinded class, tsn2_kind.h)
            let wb = if needs_wb(*v) { " if (tsn2_isheapv(x_)) tsn2_wb(s_);" } else { "" };
            let kw = if *kind != 0 && !is_num(*v) { format!(" if (!tsn2_isnum(x_)) tsn2_kind_w(tsn2_o({}), {slot}, x_);", val(*o)) } else { String::new() };
            return (format!("{{ TsnV *s_ = &TSN2_PINST(\"{slot}\", {}, {slot}, {})->s[{slot}]; TsnV x_ = {}; *s_ = x_;{wb}{kw} }}", val(*o), if *k == u32::MAX { "NULL".into() } else { kname(*k) }, val(*v)), true);
        }
        OOp::InstDef { o, k, slot, v, named, proven: true, kind, .. } => {
            let wb = if needs_wb(*v) { " if (tsn2_isheapv(*s_)) tsn2_wb(s_);" } else { "" };
            let kw = if *kind != 0 && !is_num(*v) { format!(" if (!tsn2_isnum(*s_)) tsn2_kind_w(tsn2_o({}), {slot}, *s_);", val(*o)) } else { String::new() };
            let v = val(*v);
            let nm = if *named { format!("tsn2_fn_setname({v}, {}, \"\"); ", kname(*k)) } else { String::new() };
            return (format!("{{ {nm}TsnV *s_ = &TSN2_PINST(\"{slot}\", {}, {slot}, {})->s[{slot}]; *s_ = {v};{wb}{kw} }}", val(*o), kname(*k)), true);
        }
        OOp::InstGet { site: n, o, k, d, slot, kind, .. } => {
            // (a kinded slot behind the test of the kinded class: a number, tsn2p_knum — TSN2_VERIFY checks it)
            let x = if *kind != 0 { format!("tsn2p_knum(tsn2_o(o_)->s[{slot}])") } else { format!("tsn2_o(o_)->s[{slot}]") };
            format!("({{ TsnV o_ = {}; tsn2_isobj(o_) && tsn2_o(o_)->hc == {} ? {x} : tsn2_get(o_, {}, &ic{}); }})", val(*o), hci(*d), kname(*k), site(*n))
        }
        OOp::InstSet { site: n, o, k, d, slot, v, kind, .. } => {
            let st = if needs_wb(*v) { "TSN2_STORE_SLOT" } else { "TSN2_STORE_SLOT_NOWB" };
            let set = if needs_wb(*v) { "_wb" } else if is_num(*v) { "n" } else { "" };
            let kw = if *kind != 0 && !is_num(*v) { format!(" if (!tsn2_isnum({})) tsn2_kind_break(tsn2_o(o_));", val(*v)) } else { String::new() };
            let v = val(*v);
            let h = hci(*d);
            return (format!("{{ TsnV o_ = {}; if (tsn2_isobj(o_) && tsn2_o(o_)->hc == {h}) {{ {st}(o_, {slot}, {h}, {v});{kw} }} else tsn2_set{set}(o_, {}, {v}, &ic{}); }}", val(*o), kname(*k), site(*n)), true);
        }
        OOp::InstDef { o, kv, k, d, slot, v, named, kind, .. } => {
            let st = if needs_wb(*v) { "TSN2_STORE_SLOT" } else { "TSN2_STORE_SLOT_NOWB" };
            let kw = if *kind != 0 && !is_num(*v) { format!(" if (!tsn2_isnum({})) tsn2_kind_break(tsn2_o(o_));", val(*v)) } else { String::new() };
            let v = val(*v);
            let h = hci(*d);
            let nm = if *named { format!("tsn2_fn_setname({v}, {}, \"\"); ", kname(*k)) } else { String::new() };
            return (format!("{{ TsnV o_ = {}; if (tsn2_isobj(o_) && tsn2_o(o_)->hc == {h}) {{ {nm}{st}(o_, {slot}, {h}, {v});{kw} }} else tsn2_def_field(o_, {}, {v}); }}", val(*o), val(*kv)), true);
        }
        OOp::Call { d, env, this, args } => {
            // arguments by value: the callee roots on entry what it keeps across its own allocations
            let env = match env {
                Some(f) => format!("((TsnFn2 *)tsn2_o({}))->env", val(*f)),
                None => "NULL".into(),
            };
            let this = match this {
                Some(t) => val(*t),
                None => "TSN2_UNDEF".into(),
            };
            let mut a = vec![env, this, "TSN2_UNDEF".to_string()];
            a.extend(args.iter().map(|x| val(*x)));
            format!("{}({})", fname(*d), a.join(", "))
        }
        OOp::CallMaybe { d, f, this, args, ret } => {
            let f = val(*f);
            let this = this.map_or("TSN2_UNDEF".to_string(), |t| val(t));
            let mut a = vec![format!("((TsnFn2 *)tsn2_o({f}))->env"), this.clone(), "TSN2_UNDEF".to_string()];
            a.extend(args.iter().map(|x| val(*x)));
            let none = if *ret == LTy::V { "TSN2_UNDEF" } else { "0" };
            format!("(__builtin_expect(tsn2_isobj({f}), 1) ? {}({}) : (tsn2_call({f}, {this}, 0, NULL), {none}))", fname(*d), a.join(", "))
        }
        OOp::CallG { d, f, this, args, va, ret } => {
            let all: Vec<String> = va.iter().map(|&x| val(x)).collect();
            let a = if all.is_empty() { "0, NULL".to_string() } else { format!("{}, (const TsnV[]){{{}}}", all.len(), all.join(", ")) };
            let dargs: String = args.iter().map(|&x| format!(", {}", val(x))).collect();
            let fnm = fname(*d);
            let call = boxed(*ret, format!("{fnm}(((TsnFn2 *)tsn2_o(f_))->env, t_, TSN2_UNDEF{dargs})"));
            format!("({{ TsnV f_ = {}, t_ = {}; tsn2p_isfnc(f_, e_{}) ? {call} : tsn2_call(f_, t_, {a}); }})", val(*f), val(*this), &fnm[2..])
        }
        OOp::LocalSet(n, v) => return (format!("{} = {}", local(*n), val(*v)), true),
        OOp::LocalGet(n) => local(*n),
        OOp::ToNumPrim(a) => format!("tsn2p_tonum({})", val(*a)),
        OOp::MathFn(f, a) => format!("{f}({})", val(*a)),
        OOp::MathFn2(f, a, b) => format!("{f}({}, {})", val(*a), val(*b)),
        OOp::StrCharCode(o, k) => format!("tsn2p_charcode({}, {})", val(*o), val(*k)),
        OOp::ArrIter { kind, d, arr, cb, init, ptys, ret } => arr_iter(*kind, &fname(*d), &val(*arr), &val(*cb), init.map(|x| val(x)).as_deref(), ptys, *ret),
    };
    (e, false)
}

/// The loop of IPred::ArrIter: the iteration of the runtime's native (rt/tsn2_obj.h tsn2_arr_foreach / map / filter /
/// reduce: the live length, holes skipped, map's result of the initial length, ArraySpecies), calling the direct entry.
fn arr_iter(kind: u8, f: &str, arr: &str, cb: &str, init: Option<&str>, ptys: &[LTy], ret: LTy) -> String {
    let from_v = |t: LTy, x: &str| match t {
        LTy::F64 => format!("TSN2_UNBOX_F64({x})"),
        LTy::I32 => format!("(int32_t)TSN2_UNBOX_F64({x})"),
        LTy::I64 => format!("(int64_t)TSN2_UNBOX_F64({x})"),
        LTy::Bool => format!("TSN2_UNBOX_BOOL({x})"),
        _ => x.to_string(),
    };
    let from_idx = |t: LTy| match t {
        LTy::F64 => "(double)ii_".to_string(),
        LTy::I32 => "(int32_t)ii_".to_string(),
        LTy::I64 => "(int64_t)ii_".to_string(),
        _ => "tsn2_numr((double)ii_)".to_string(),
    };
    let to_v = |x: &str| match ret {
        LTy::F64 => format!("tsn2_numr({x})"),
        LTy::I32 | LTy::I64 => format!("tsn2_numr((double){x})"),
        LTy::Bool => format!("tsn2_bool({x})"),
        _ => x.to_string(),
    };
    let truthy = |x: &str| match ret {
        LTy::Bool => x.to_string(),
        LTy::F64 => format!("({x} != 0 && {x} == {x})"),
        LTy::I32 | LTy::I64 => format!("({x} != 0)"),
        _ => format!("tsn2_truthy({x})"),
    };
    // the values the native passes, by position: (element, index, array) or (accumulator, element, index, array)
    let given: Vec<&str> = if kind == 3 { vec!["iacc_", "ix_", "#i", "ia_"] } else { vec!["ix_", "#i", "ia_"] };
    let mut args = vec!["((TsnFn2 *)tsn2_o(if_))->env".to_string(), "TSN2_UNDEF".into(), "TSN2_UNDEF".into()];
    for (j, &t) in ptys.iter().enumerate() {
        args.push(match given.get(j) {
            Some(&"#i") => from_idx(t),
            Some(x) => from_v(t, x),
            None => from_v(t, "TSN2_UNDEF"),
        });
    }
    let call = format!("{f}({})", args.join(", "));
    let ty = ctyname(ret);
    let head = format!("TsnV ia_ = {arr}; TsnV if_ = {cb}; ");
    let elem = "TsnV ix_ = tsn2_arr_get(TSN2_PARR(ia_), ii_); if (ix_ == TSN2_HOLE) continue; ";
    // the length when the iteration starts (elements the callback pushes are not visited), checked against the live one
    let lp = "uint32_t in_ = TSN2_PARR(ia_)->len; ";
    let cond = "ii_ < in_ && ii_ < TSN2_PARR(ia_)->len";
    match kind {
        0 => format!("({{ {head}{lp}for (uint32_t ii_ = 0; {cond}; ii_++) {{ {elem}{call}; if (tsn2_pend) break; }} TSN2_UNDEF; }})"),
        1 => format!(
            "({{ {head}uint32_t in_ = TSN2_PARR(ia_)->len; TsnV ir_ = tsn2_new_arr_holes(in_); for (uint32_t ii_ = 0; ii_ < in_ && ii_ < TSN2_PARR(ia_)->len; ii_++) {{ {elem}{ty} iy_ = {call}; if (tsn2_pend) break; tsn2_arr_put(TSN2_PARR(ir_), ii_, {}); }} tsn2_pend ? TSN2_UNDEF : tsn2_arr_species(ia_, ir_, in_, false); }})",
            to_v("iy_")
        ),
        2 => format!(
            "({{ {head}{lp}TsnV ir_ = tsn2_new_arr(0, NULL); for (uint32_t ii_ = 0; {cond}; ii_++) {{ {elem}{ty} iy_ = {call}; if (tsn2_pend) break; if ({}) (void)tsn2p_arr_push1(ir_, ix_); }} tsn2_pend ? TSN2_UNDEF : tsn2_arr_species(ia_, ir_, 0, false); }})",
            truthy("iy_")
        ),
        _ => format!(
            "({{ {head}{lp}TsnV iacc_ = {}; for (uint32_t ii_ = 0; {cond}; ii_++) {{ {elem}{ty} iy_ = {call}; if (tsn2_pend) break; iacc_ = {}; }} iacc_; }})",
            init.unwrap_or("TSN2_UNDEF"),
            to_v("iy_")
        ),
    }
}

/// C type of a local / value
/// the instance hidden class of constructor d (NewInst / InstSlot): a file-scope tentative definition in every function that
/// uses it (repeatable in C), so each translation unit has one
pub(super) fn hci(d: DeclId) -> String {
    format!("hci_{:016x}", d.0)
}
/// the tsn2_proto_epoch at which a guarded NewInst (tsn2p_new_inst_g) of constructor d tested its prototype chain
pub(super) fn hge(d: DeclId) -> String {
    format!("hge_{:016x}", d.0)
}
/// the declarations a function's optimized operations need before its text; own(n): site n's cache is a variable of its own
pub fn decls<'a>(ops: impl Iterator<Item = &'a OOp>, site: &dyn Fn(u32) -> String, own: &dyn Fn(u32) -> bool) -> String {
    let ops: Vec<&OOp> = ops.collect();
    let pics: String = ops.iter().filter_map(|o| if let OOp::PrivGet(n, ..) | OOp::PrivSet(n, ..) | OOp::GetM(n, ..) | OOp::LoadM(n, ..) | OOp::CallM(n, ..) | OOp::BorrowSet(n, ..) | OOp::CallMD(n, ..) | OOp::CallNativeS(n, ..) | OOp::StartsWithCat(Some((n, _)), ..) | OOp::DvGet { site: n, .. } = o && own(*n) { Some(format!("static TsnPIC2 *pic{} TSN2_ICSEC;\n", site(*n))) } else { None }).collect();
    let mut ds: Vec<DeclId> = ops
        .iter()
        .filter_map(|o| match o {
            OOp::NewInst { d, .. } | OOp::InstGet { d, .. } | OOp::InstSet { d, .. } | OOp::InstDef { d, .. } => Some(*d),
            _ => None,
        })
        .collect();
    ds.sort();
    ds.dedup();
    let mut gs: Vec<DeclId> = ops.iter().filter_map(|o| if let OOp::NewInst { d, guard: true, .. } = o { Some(*d) } else { None }).collect();
    gs.sort();
    gs.dedup();
    ds.iter().map(|&d| format!("static TsnHC2 *{} TSN2_ICSEC;\n", hci(d))).collect::<String>()
        + &gs.iter().map(|&d| format!("static uint64_t {} TSN2_ICSEC;\n", hge(d))).collect::<String>()
        + &pics
}

/// The stack buffers of a function's stack-allocated literals (rt/tsn2_stk.h), inside the function: (declarations,
/// their numbers in order). One per site: a site in a loop reuses it (the analysis proves no object of an earlier
/// iteration is alive then).
pub fn stack_decls<'a>(ops: impl Iterator<Item = &'a OOp>) -> (String, Vec<u32>) {
    let mut ns: Vec<(u32, u32)> = ops
        .filter_map(|o| match o {
            OOp::NewLit(sh, _, _, Some(n), _) => Some((*n, sh.cap)),
            OOp::NewInst { stk: Some(x), .. } => Some(*x),
            OOp::GetterStk(_, _, n) => Some((*n, 8)),   // TsnFn2 + one captured value (tsn2_stk.h)
            OOp::NewArrStk(_, n, cap) => Some((*n, 4 + cap)),   // the array's 4 words, the element block's header
            _ => None,
        })
        .collect();
    ns.sort();
    ns.dedup();
    (ns.iter().map(|(n, cap)| format!("  TSN2_STK_DECL({n}, {cap});\n")).collect(), ns.iter().map(|x| x.0).collect())
}

pub fn cty(t: LTy) -> &'static str {
    ctyname(t)
}

/// The program's C text with the runtime configuration the optimizations need: `ek` compiles the runtime with elements
/// kinds (rt/tsn2_arr.h), which the specialized array accesses rely on.
pub fn prelude(opts: super::predict::Opts, c: String) -> String {
    let c = with_links(c);
    // a one-file program's property reads take entry 0 on a prototype inline too (rt/tsn2_opt.h TSN2_GETM_PROTO;
    // split programs — pi — keep the smaller inline test; TSN_V2_GETMP=0: off)
    let c = if std::env::var_os("TSN_V2_SPLIT").is_none_or(|d| d.is_empty()) && std::env::var("TSN_V2_GETMP").map_or(true, |v| v != "0") {
        c.replacen("#include \"tsn2.h\"", "#define TSN2_GETM_PROTO 1\n#include \"tsn2.h\"", 1)
    } else {
        c
    };
    let c = if super::predict::contract::mode() != 0 { c.replacen("#include \"tsn2.h\"", "#define TSN2_CTR 1\n#include \"tsn2.h\"", 1) } else { c };
    let c = if super::acccount::on() { c.replacen("#include \"tsn2.h\"", "#define TSN2_ACC 1\n#include \"tsn2.h\"", 1) } else { c };
    let c = match super::assume::mode() {
        super::assume::M::Count => c.replacen("#include \"tsn2.h\"", "#define TSN2_ASM 1\n#include \"tsn2.h\"", 1),
        super::assume::M::On if std::env::var("TSN_V2_ASSUME_CNT").is_ok_and(|v| v == "1") => c.replacen("#include \"tsn2.h\"", "#define TSN2_ASMON 1\n#define TSN2_ASMCNT 1\n#include \"tsn2.h\"", 1),
        super::assume::M::On => c.replacen("#include \"tsn2.h\"", "#define TSN2_ASMON 1\n#include \"tsn2.h\"", 1),
        super::assume::M::Off => c,
    };
    let c = if super::acccount::guard_on() { c.replacen("#include \"tsn2.h\"", "#define TSN2_GCOUNT 1\n#include \"tsn2.h\"", 1) } else { c };
    let c = if super::acccount::init_on() { c.replacen("#include \"tsn2.h\"", "#define TSN2_ACCINIT 1\n#include \"tsn2.h\"", 1) } else { c };
    let c = if super::esccount::on() { c.replacen("#include \"tsn2.h\"", "#define TSN2_ESC 1\n#include \"tsn2.h\"", 1) } else { c };
    let c = if super::acccount::origin_on() { c.replacen("#include \"tsn2.h\"", "#define TSN2_ORG 1\n#include \"tsn2.h\"", 1) } else { c };
    // TSN_V2_CHECK_PROOFS: proofs are checked at run time (rt/tsn2_opt.h, TSN2_VERIFY)
    let c = if opts.check { c.replacen("#include \"tsn2.h\"", "#define TSN2_VERIFY 1\n#include \"tsn2.h\"", 1) } else { c };
    if opts.eager {
        c.replacen("#include \"tsn2.h\"", "#define TSN2_EK 1\n#define TSN2_EK_EAGER 1\n#include \"tsn2.h\"", 1)
    } else if opts.ek {
        c.replacen("#include \"tsn2.h\"", "#define TSN2_EK 1\n#include \"tsn2.h\"", 1)
    } else {
        c
    }
}

/// Libraries linked or compiled in on demand (the program's link set): an entry is named for its library and lists the
/// prefixes of its natives. A program whose C calls a native `__tsn2_<prefix>_…` gets `#define TSN2_<NAME> 1` (the runtime
/// then compiles that library's natives, e.g. rt/tsn2_icu.h) and a `// tsn2-link: <name>` line, which tools/v2-libs.sh
/// turns into linker arguments (none for the libraries that are part of the runtime or loaded with dlopen). Read off the
/// final C, so cached units (TSN_V2_CACHE) count the same as freshly lowered ones.
///   icu: Intl (icu/'s libtsn_icu.a); icuseg: Intl.Segmenter, icu's library plus its word dictionaries;
///   net: node:tls sessions (rt/tsn2_tls.h) and fetch's transport (rt/tsn2_fetchnet.h), over net/'s libtsn_net.a;
///   zlib: node:zlib (rt/tsn2_zlib.h, the system libz / libbrotli through dlopen: nothing to link);
///   http: the HTTP parser (llhttp in rt/third_party, rt/tsn2_http.h: compiled in, nothing to link);
///   sqlite: node:sqlite (rt/tsn2_sqlite.h), over the SQLite in net/'s libtsn_net.a;
///   ossl: node:crypto's ciphers, keys and signatures (rt/tsn2_ossl.h, the system libcrypto through dlopen: nothing to link);
///   relegacy: RegExp.$1 and the other legacy statics (rt/tsn2_regex.h keeps the last match: nothing to link);
///   gpu: tsn:gpu (rt/tsn2_gpu.h), over gpu/'s libtsn_gpu.a and wgpu-native;
///   win: tsn:window and tsn:text (rt/tsn2_win.h), over win/'s libtsn_win.a (AppKit, CoreText);
///   wasm: WebAssembly (rt/tsn2_wasm.h) and the C of the program's modules (src/wasm.rs).
const LINK_LIBS: &[(&str, &[&str])] =
    &[("icu", &["icu"]), ("icuseg", &["icuseg"]), ("net", &["tls", "net"]), ("zlib", &["zlib", "brotli"]), ("http", &["hp"]), ("wasm", &["wasm"]), ("sqlite", &["sqlite"]), ("ossl", &["ossl"]), ("relegacy", &["relegacy"]), ("gpu", &["gpu"]), ("win", &["win", "text"])];
pub fn link_set(c: &str) -> Vec<&'static str> {
    LINK_LIBS
        .iter()
        .filter(|(_, prefixes)| {
            prefixes.iter().any(|p| {
                let pat = format!("__tsn2_{p}_");
                c.match_indices(&pat).any(|(i, _)| {
                    let rest = &c[i + pat.len()..];
                    let id = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
                    id > 0 && rest[id..].starts_with('(')
                })
            })
        })
        .map(|(l, _)| *l)
        .collect()
}
/// TSN_V2_STACKS=full: Error.stack keeps the frames C optimization would drop (inlining, sibling calls): a
/// `// tsn2-link: stacks-full` line, which tools/v2-libs.sh turns into C flags (rt/tsn2_stack.h)
pub fn stacks_full() -> bool {
    std::env::var("TSN_V2_STACKS").is_ok_and(|v| v == "full")
}
fn with_links(c: String) -> String {
    let libs = link_set(&c);
    let full = stacks_full();
    if libs.is_empty() && !full {
        return c;
    }
    let mut pre = String::new();
    if full {
        pre.push_str("// tsn2-link: stacks-full\n");
    }
    for l in libs {
        pre.push_str(&format!("// tsn2-link: {l}\n#define TSN2_{} 1\n", l.to_ascii_uppercase()));
    }
    pre.push_str("#include \"tsn2.h\"");
    c.replacen("#include \"tsn2.h\"", &pre, 1)
}

/// A direct call's result (C text) in representation `ret`, as a V
fn boxed(ret: LTy, c: String) -> String {
    match ret {
        LTy::V => c,
        LTy::F64 => format!("tsn2_numr({c})"),
        LTy::Bool => format!("tsn2_bool({c})"),
        LTy::I32 | LTy::I64 => format!("tsn2_numr((double)({c}))"),
        LTy::Cell => unreachable!("cell result"),
    }
}

/// natives whose number argument takes an inline path (OOp::CallNative): the C expression of the result from `d_`
const NUM_FAST: &[(&str, &str)] = &[
    ("tsn2_number_call", "a_"),
    ("tsn2_number_isinteger", "tsn2_bool(fabs(d_) < 9007199254740992.0 ? (double)(int64_t)d_ == d_ : d_ - d_ == 0)"),
    ("tsn2_number_isnan", "tsn2_bool(d_ != d_)"),
    ("tsn2_number_isfinite", "tsn2_bool(d_ - d_ == 0)"),
    ("tsn2_global_isnan", "tsn2_bool(d_ != d_)"),
    ("tsn2_global_isfinite", "tsn2_bool(d_ - d_ == 0)"),
];

/// the class test in front of a CallNativeS native (IPred::StrMaybe / DateMaybe), by the native's name
pub fn native_test(f: &str) -> &'static str {
    if f.starts_with("tsn2_datep_") {
        "tsn2_isdate0"
    } else if f.starts_with("tsn2_rep_") {
        "tsn2_isregexp0"
    } else if f.starts_with("tsn2_arr_") {
        "tsn2_isarr0"
    } else if f == "tsn2_collm_get" || f == "tsn2_collm_set" {
        "tsn2_ismap0"
    } else if f == "tsn2_collm_sadd" {
        "tsn2_isset0"
    } else if f.starts_with("tsn2_collm_") {
        "tsn2_iscoll0"
    } else if f.starts_with("tsn2_numproto_") {
        "tsn2_isnum"
    } else {
        "tsn2_isstr"
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Z3-verified LIR rewrite rules integration (src/lir_opt_verified.rs, generated from tools/fv/rules.tsnopt)

const FV_MAX_SAFE_I128: i128 = 9_007_199_254_740_991;

fn lval_range_of(s: &Sp, l: LVal) -> super::predict::Range {
    s.opt.lval_range.get(l as usize).copied().unwrap_or(super::predict::Range::ANY)
}

fn ensure_lval_slot(s: &mut Sp, l: LVal) {
    let idx = l as usize;
    if s.opt.lval_def.len() <= idx {
        s.opt.lval_def.resize(idx + 1, None);
    }
    if s.opt.lval_range.len() <= idx {
        s.opt.lval_range.resize(idx + 1, super::predict::Range::ANY);
    }
}

/// Record the defining location and intrinsic sound range of a newly pushed LIR instruction.
pub(super) fn note_push(s: &mut Sp, d: LVal, bi: usize, ii: usize, op: &LOp) {
    use super::predict::{range_bin, Range};
    let r = match op {
        LOp::ConstF64(c) => Range::exact(*c),
        LOp::Opt(OOp::ConstI32(k)) => Range::exact(*k as f64),
        LOp::Opt(OOp::Conv(LTy::I32, LTy::F64 | LTy::I64, a)) => {
            let ar = lval_range_of(s, *a);
            if ar.is_i32() { ar } else { Range::I32 }
        }
        LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, a)) => lval_range_of(s, *a),
        LOp::Opt(OOp::Conv(LTy::F64, LTy::I32, a)) => {
            let ar = lval_range_of(s, *a);
            if ar.is_i32() { ar } else { Range::I32 }
        }
        LOp::Opt(OOp::Conv(LTy::F64, LTy::I64, a)) => {
            let ar = lval_range_of(s, *a);
            if ar.is_i53() { ar } else { Range::ANY }
        }
        LOp::Opt(OOp::BitBin(BinOp::UShr, ..)) => Range::U32,
        LOp::Opt(OOp::BitBin(..)) | LOp::Opt(OOp::ToI32(..)) => Range::I32,
        LOp::Opt(OOp::IntBin(bop, a, b)) => range_bin(*bop, lval_range_of(s, *a), lval_range_of(s, *b)),
        LOp::Opt(OOp::ArrLen(_) | OOp::TaLen(_) | OOp::StrLen(_)) => Range::U32,
        _ => Range::ANY,
    };
    ensure_lval_slot(s, d);
    s.opt.lval_def[d as usize] = Some((bi, ii));
    s.opt.lval_range[d as usize] = r;
}

/// Record the proven SSA range of a MIR value onto its freshly-allocated numeric LVal.
pub(super) fn note_mir_range(s: &mut Sp, v: mir::ValId, l: LVal) {
    if !matches!(s.ty_of(l), LTy::F64 | LTy::I32 | LTy::I64) {
        return;
    }
    let Some(r) = s.pred.ranges.get(v as usize).copied() else { return };
    if !r.int {
        return;
    }
    ensure_lval_slot(s, l);
    let cur = s.opt.lval_range[l as usize];
    if !cur.int {
        s.opt.lval_range[l as usize] = r;
    } else {
        let lo = cur.lo.max(r.lo);
        let hi = cur.hi.min(r.hi);
        if lo <= hi {
            s.opt.lval_range[l as usize] = super::predict::Range { lo, hi, int: true };
        }
    }
}

struct SpRewriteCtx<'a, 'b>(&'a mut Sp<'b>);

impl SpRewriteCtx<'_, '_> {
    fn range(&self, v: LVal) -> super::predict::Range {
        lval_range_of(self.0, v)
    }
}

impl super::lir_opt_verified::RewriteCtx for SpRewriteCtx<'_, '_> {
    fn def(&self, v: LVal) -> Option<&LOp> {
        let (bi, ii) = (*self.0.opt.lval_def.get(v as usize)?)?;
        Some(&self.0.out.blocks[bi].insts[ii].op)
    }
    fn const_f64_bits(&self, v: LVal) -> Option<u64> {
        match self.def(v) {
            Some(LOp::ConstF64(c)) => Some(c.to_bits()),
            _ => None,
        }
    }
    fn const_i32(&self, v: LVal) -> Option<i32> {
        match self.def(v) {
            Some(LOp::Opt(OOp::ConstI32(k))) => Some(*k),
            Some(LOp::Opt(OOp::Conv(LTy::F64, LTy::I32, f))) => {
                let bits = self.const_f64_bits(*f)?;
                let c = f64::from_bits(bits);
                if c.is_finite() && c.fract() == 0.0 && c >= -2147483648.0 && c <= 2147483647.0 {
                    Some(c as i32)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    fn no_neg_zero(&self, v: LVal) -> bool {
        if self.range(v).int {
            return true;
        }
        if let Some(bits) = self.const_f64_bits(v) {
            return bits != (-0.0_f64).to_bits();
        }
        matches!(self.def(v), Some(LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, LTy::F64, _))))
    }
    fn not_nan(&self, v: LVal) -> bool {
        if self.range(v).int {
            return true;
        }
        if let Some(bits) = self.const_f64_bits(v) {
            return !f64::from_bits(bits).is_nan();
        }
        matches!(self.def(v), Some(LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, LTy::F64, _))))
    }
    fn finite(&self, v: LVal) -> bool {
        if self.range(v).int {
            return true;
        }
        if let Some(bits) = self.const_f64_bits(v) {
            return f64::from_bits(bits).is_finite();
        }
        matches!(self.def(v), Some(LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, LTy::F64, _))))
    }
    fn non_neg(&self, v: LVal) -> bool {
        let r = self.range(v);
        if r.int && r.lo >= 0.0 {
            return true;
        }
        if let Some(bits) = self.const_f64_bits(v) {
            let c = f64::from_bits(bits);
            return c.is_nan() || !c.is_sign_negative();
        }
        false
    }
    fn is_i32(&self, v: LVal) -> bool {
        if self.range(v).is_i32() {
            return true;
        }
        if let Some(bits) = self.const_f64_bits(v) {
            let c = f64::from_bits(bits);
            return c.is_finite()
                && bits != (-0.0_f64).to_bits()
                && c.fract() == 0.0
                && c >= -2147483648.0
                && c <= 2147483647.0;
        }
        matches!(self.def(v), Some(LOp::Opt(OOp::Conv(LTy::I32, LTy::F64, _))))
    }
    fn is_int_in_range(&self, v: LVal, lo: i64, hi: i64) -> bool {
        let r = self.range(v);
        r.int && (r.lo as i64) >= lo && (r.hi as i64) <= hi
    }
    fn fits_i64_add(&self, a: LVal, b: LVal) -> bool {
        let (ra, rb) = (self.range(a), self.range(b));
        if !ra.is_i53() || !rb.is_i53() {
            return false;
        }
        let lo = (ra.lo as i128) + (rb.lo as i128);
        let hi = (ra.hi as i128) + (rb.hi as i128);
        lo >= -FV_MAX_SAFE_I128 && hi <= FV_MAX_SAFE_I128
    }
    fn fits_i64_sub(&self, a: LVal, b: LVal) -> bool {
        let (ra, rb) = (self.range(a), self.range(b));
        if !ra.is_i53() || !rb.is_i53() {
            return false;
        }
        let lo = (ra.lo as i128) - (rb.hi as i128);
        let hi = (ra.hi as i128) - (rb.lo as i128);
        lo >= -FV_MAX_SAFE_I128 && hi <= FV_MAX_SAFE_I128
    }
    fn fits_i64_mul(&self, a: LVal, b: LVal) -> bool {
        let (ra, rb) = (self.range(a), self.range(b));
        if !ra.is_i53() || !rb.is_i53() {
            return false;
        }
        let a_has_zero = ra.lo <= 0.0 && ra.hi >= 0.0;
        let b_has_zero = rb.lo <= 0.0 && rb.hi >= 0.0;
        if (a_has_zero && rb.lo < 0.0) || (b_has_zero && ra.lo < 0.0) {
            return false;
        }
        let corners = [
            (ra.lo as i128) * (rb.lo as i128),
            (ra.lo as i128) * (rb.hi as i128),
            (ra.hi as i128) * (rb.lo as i128),
            (ra.hi as i128) * (rb.hi as i128),
        ];
        corners.into_iter().all(|p| (-FV_MAX_SAFE_I128..=FV_MAX_SAFE_I128).contains(&p))
    }
    fn emit(&mut self, ty: LTy, op: LOp) -> LVal {
        self.0.push_raw(ty, op)
    }
    fn emit_const_i32(&mut self, val: i32) -> LVal {
        self.0.push_raw(LTy::I32, LOp::Opt(OOp::ConstI32(val)))
    }
}

/// Try Z3-verified rewrite rules on candidate pure LIR ops before emitting a new instruction.
pub(super) fn try_verified_rewrite(s: &mut Sp, t: LTy, op: &LOp) -> Option<LVal> {
    if !matches!(
        op,
        LOp::F64Bin(..)
            | LOp::F64Cmp(..)
            | LOp::F64Neg(..)
            | LOp::Opt(OOp::Conv(..) | OOp::BitBin(..) | OOp::IntBin(..) | OOp::IntCmp(..))
    ) {
        return None;
    }
    let mut ctx = SpRewriteCtx(s);
    let r = super::lir_opt_verified::try_rewrite(&mut ctx, op)?;
    debug_assert_eq!(s.ty_of(r), t, "verified rewrite preserved LTy");
    Some(r)
}

#[cfg(test)]
mod number_tests {
    use super::*;
    use crate::hir::{FnKind, HTy};
    use crate::lir::{LExc, LFunc, Strings};
    use crate::mir::{Block, Exc, Func, Inst, MTy, Term};
    use crate::predict::FuncPred;

    fn lower(name: &str, native: Option<&'static str>, arg: Rep, keep_receiver: bool) -> LFunc {
        let inst = |dst, op, exc| Inst { dst, op, exc, hint: HTy::Other, src: 0 };
        let insts = vec![
            inst(0, Op::Param(0), Exc::None),
            inst(1, Op::Global("Number".into()), Exc::Ret),
            inst(2, Op::CallMethod(1, name.into(), vec![0], None), Exc::Ret),
        ];
        let m = Func {
            id: DeclId(1), name: String::new(), nparams: 1, tys: vec![MTy::V; 3],
            blocks: vec![Block { params: vec![], insts, term: Term::Return(if keep_receiver { 1 } else { 2 }) }],
            is_init: false, kind: FnKind::Arrow, rest: false, inst_hint: 0, length: 1, ncaptures: 0, gk: Default::default(), locs: vec![],
        };
        let mut p = FuncPred::none(&m);
        p.sig.params[0] = arg;
        p.reps[0] = arg;
        p.insts.insert(1, IPred::GPin);
        if let Some(f) = native {
            p.insts.insert(2, IPred::GNative(f));
            p.reps[2] = Rep::Bool;
            if !keep_receiver { p.sig.ret = Rep::Bool; }
        }
        let l = crate::lir::specialize(&m, &mut Strings::default(), &p, &Default::default());
        crate::lir_verify::check(&l).unwrap();
        l
    }

    #[test]
    fn fixed_number_predicates_are_unboxed_only_for_numbers() {
        for (name, f) in [("isFinite", "tsn2_number_isfinite"), ("isNaN", "tsn2_number_isnan")] {
            for arg in [Rep::F64, Rep::I32, Rep::I64] {
                let l = lower(name, Some(f), arg, false);
                let ops = &l.blocks[0].insts;
                assert!(ops.iter().all(|i| matches!(i.exc, LExc::None) && l.tys[i.dst as usize] != LTy::V));
                assert!(matches!(ops.last().unwrap().op, LOp::F64Cmp(..)));
            }
            for arg in [Rep::V, Rep::Bool] {
                let l = lower(name, Some(f), arg, false);
                assert!(l.blocks[0].insts.iter().any(|i| matches!(i.op, LOp::Opt(OOp::CallNative(..)))));
            }
        }
    }

    #[test]
    fn conditional_unbox_does_not_replace_a_value_at_the_join() {
        let inst = |dst, op| Inst { dst, op, exc: Exc::None, hint: HTy::Other, src: 0 };
        let slot = DeclId(2);
        // The module slot is boxed, but the value at this load is a known integer.
        let m = Func {
            id: DeclId(1), name: String::new(), nparams: 1, tys: vec![MTy::V; 4],
            blocks: vec![
                Block { params: vec![], insts: vec![inst(0, Op::Param(0)), inst(1, Op::LoadModVar(slot))],
                    term: Term::Branch(0, 1, vec![], 2, vec![]) },
                Block { params: vec![], insts: vec![inst(2, Op::Global("Number".into())),
                    inst(3, Op::CallMethod(2, "isFinite".into(), vec![1], None))], term: Term::Jump(2, vec![]) },
                Block { params: vec![], insts: vec![], term: Term::Return(1) },
            ],
            is_init: false, kind: FnKind::Arrow, rest: false, inst_hint: 0, length: 1, ncaptures: 0, gk: Default::default(), locs: vec![],
        };
        let mut p = FuncPred::none(&m);
        p.sig.params[0] = Rep::Bool;
        p.reps[0] = Rep::Bool;
        p.mods.insert(slot, Rep::V);
        p.reps[1] = Rep::I32;
        p.reps[3] = Rep::Bool;
        p.insts.insert(2, IPred::GPin);
        p.insts.insert(3, IPred::GNative("tsn2_number_isfinite"));
        let l = crate::lir::specialize(&m, &mut Strings::default(), &p, &Default::default());
        crate::lir_verify::check(&l).unwrap();
        let load = l.blocks[0].insts.iter().find(|i| matches!(i.op, LOp::LoadMod(d) if d == slot)).unwrap().dst;
        assert!(l.blocks[1].insts.iter().any(|i| matches!(i.op, LOp::Opt(OOp::Unbox(LTy::I32, v)) if v == load)));
        assert!(matches!(l.blocks[2].term, crate::lir::LTerm::Return(v) if v == load));
    }

    #[test]
    fn number_is_integer_keeps_inline_native_path() {
        for arg in [Rep::F64, Rep::I32, Rep::I64] {
            let l = lower("isInteger", Some("tsn2_number_isinteger"), arg, false);
            let ops = &l.blocks[0].insts;
            assert!(ops.iter().any(|i| matches!(i.op, LOp::Opt(OOp::CallNative("tsn2_number_isinteger", _, _)))));
            assert!(!ops.iter().any(|i| matches!(i.op, LOp::Opt(OOp::MathFn("tsn2p_trunc", _)))));
        }
    }

    #[test]
    fn number_receiver_and_unproven_method_are_still_read() {
        let l = lower("isFinite", Some("tsn2_number_isfinite"), Rep::F64, true);
        assert!(l.blocks[0].insts.iter().any(|i| matches!(&i.op, LOp::Opt(OOp::Raw(s, ..)) if s == "tsn2_gp_Number")));
        let l = lower("isFinite", None, Rep::F64, false);
        assert!(l.blocks[0].insts.iter().any(|i| matches!(i.exc, LExc::Ret)));
    }
}

#[cfg(test)]
mod verified_tests {
    use super::super::hir::BinOp;
    use super::super::lir::{LOp, LTy, LVal};
    use super::super::lir_opt_verified::{self, RewriteCtx};
    use super::super::predict::Range;
    use super::{OOp, FV_MAX_SAFE_I128};

    #[derive(Default)]
    struct MockCtx {
        defs: Vec<Option<LOp>>,
        tys: Vec<LTy>,
        ranges: Vec<Range>,
    }

    impl MockCtx {
        fn add_val(&mut self, ty: LTy, op: Option<LOp>, range: Range) -> LVal {
            let id = self.tys.len() as LVal;
            self.tys.push(ty);
            self.defs.push(op);
            self.ranges.push(range);
            id
        }
        fn f64_const(&mut self, c: f64) -> LVal {
            self.add_val(LTy::F64, Some(LOp::ConstF64(c)), Range::exact(c))
        }
        fn i32_const(&mut self, k: i32) -> LVal {
            self.add_val(
                LTy::I32,
                Some(LOp::Opt(OOp::ConstI32(k))),
                Range::exact(k as f64),
            )
        }
    }

    impl RewriteCtx for MockCtx {
        fn def(&self, v: LVal) -> Option<&LOp> {
            self.defs.get(v as usize).and_then(|o| o.as_ref())
        }
        fn const_f64_bits(&self, v: LVal) -> Option<u64> {
            match self.def(v) {
                Some(LOp::ConstF64(c)) => Some(c.to_bits()),
                _ => None,
            }
        }
        fn const_i32(&self, v: LVal) -> Option<i32> {
            match self.def(v) {
                Some(LOp::Opt(OOp::ConstI32(k))) => Some(*k),
                _ => None,
            }
        }
        fn no_neg_zero(&self, v: LVal) -> bool {
            self.ranges[v as usize].int
                || self.const_f64_bits(v).is_some_and(|b| b != (-0.0_f64).to_bits())
        }
        fn not_nan(&self, v: LVal) -> bool {
            self.ranges[v as usize].int
                || self.const_f64_bits(v).is_some_and(|b| !f64::from_bits(b).is_nan())
        }
        fn finite(&self, v: LVal) -> bool {
            self.ranges[v as usize].int
                || self.const_f64_bits(v).is_some_and(|b| f64::from_bits(b).is_finite())
        }
        fn non_neg(&self, v: LVal) -> bool {
            let r = self.ranges[v as usize];
            (r.int && r.lo >= 0.0)
                || self.const_f64_bits(v).is_some_and(|b| {
                    let c = f64::from_bits(b);
                    c.is_nan() || !c.is_sign_negative()
                })
        }
        fn is_i32(&self, v: LVal) -> bool {
            self.ranges[v as usize].is_i32()
        }
        fn is_int_in_range(&self, v: LVal, lo: i64, hi: i64) -> bool {
            let r = self.ranges[v as usize];
            r.int && (r.lo as i64) >= lo && (r.hi as i64) <= hi
        }
        fn fits_i64_add(&self, a: LVal, b: LVal) -> bool {
            let (ra, rb) = (self.ranges[a as usize], self.ranges[b as usize]);
            ra.is_i53()
                && rb.is_i53()
                && (ra.lo as i128) + (rb.lo as i128) >= -FV_MAX_SAFE_I128
                && (ra.hi as i128) + (rb.hi as i128) <= FV_MAX_SAFE_I128
        }
        fn fits_i64_sub(&self, a: LVal, b: LVal) -> bool {
            let (ra, rb) = (self.ranges[a as usize], self.ranges[b as usize]);
            ra.is_i53()
                && rb.is_i53()
                && (ra.lo as i128) - (rb.hi as i128) >= -FV_MAX_SAFE_I128
                && (ra.hi as i128) - (rb.lo as i128) <= FV_MAX_SAFE_I128
        }
        fn fits_i64_mul(&self, a: LVal, b: LVal) -> bool {
            let (ra, rb) = (self.ranges[a as usize], self.ranges[b as usize]);
            if !ra.is_i53() || !rb.is_i53() {
                return false;
            }
            let az = ra.lo <= 0.0 && ra.hi >= 0.0;
            let bz = rb.lo <= 0.0 && rb.hi >= 0.0;
            if (az && rb.lo < 0.0) || (bz && ra.lo < 0.0) {
                return false;
            }
            [
                (ra.lo as i128) * (rb.lo as i128),
                (ra.lo as i128) * (rb.hi as i128),
                (ra.hi as i128) * (rb.lo as i128),
                (ra.hi as i128) * (rb.hi as i128),
            ]
            .into_iter()
            .all(|p| (-FV_MAX_SAFE_I128..=FV_MAX_SAFE_I128).contains(&p))
        }
        fn emit(&mut self, ty: LTy, op: LOp) -> LVal {
            self.add_val(ty, Some(op), Range::ANY)
        }
        fn emit_const_i32(&mut self, val: i32) -> LVal {
            self.i32_const(val)
        }
    }

    #[test]
    fn verified_metadata_present() {
        assert_eq!(lir_opt_verified::RULE_COUNT, 28);
        assert_eq!(lir_opt_verified::RULE_NAMES.len(), 28);
        assert_eq!(lir_opt_verified::RULES_SHA256.len(), 64);
        assert_eq!(lir_opt_verified::Z3_VERSION, "5.5.0");
    }

    #[test]
    fn verified_f64_algebraic_and_edge_guards() {
        let mut c = MockCtx::default();
        let any_x = c.add_val(LTy::F64, None, Range::ANY);
        let pos_x = c.add_val(LTy::F64, None, Range::new(0.0, 100.0));
        let neg_x = c.add_val(LTy::F64, None, Range::new(-100.0, -1.0));
        let p0 = c.f64_const(0.0);
        let n0 = c.f64_const(-0.0);
        let one = c.f64_const(1.0);
        let m1 = c.f64_const(-1.0);

        // f64_add_pos_zero: fires with no_neg_zero, refuses unknown (may be -0.0)
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Add, pos_x, p0)), Some(pos_x));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Add, any_x, p0)), None);
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Add, pos_x, n0)), None);

        // f64_sub_pos_zero: fires unconditionally for +0.0, refuses -0.0!
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Sub, any_x, p0)), Some(any_x));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Sub, any_x, n0)), None);

        // f64_mul_one & f64_mul_neg_one
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, any_x, one)), Some(any_x));
        let neg_r = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, any_x, m1)).unwrap();
        assert!(matches!(c.def(neg_r), Some(LOp::F64Neg(x)) if *x == any_x));

        // f64_mul_pos_zero: fires for non-neg finite, refuses negative and unknown
        let z_r = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, pos_x, p0)).unwrap();
        assert_eq!(c.const_f64_bits(z_r), Some(0.0_f64.to_bits()));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, neg_x, p0)), None);
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, any_x, p0)), None);

        // f64_double_neg
        let n1 = c.emit(LTy::F64, LOp::F64Neg(any_x));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Neg(n1)), Some(any_x));

        // f64_sub_self: fires for finite, refuses unknown (NaN / Inf)
        let s_r = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Sub, pos_x, pos_x)).unwrap();
        assert_eq!(c.const_f64_bits(s_r), Some(0.0_f64.to_bits()));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Sub, any_x, any_x)), None);

        // f64_eq_self: fires for not_nan, refuses unknown (NaN)
        let e_r = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Cmp(BinOp::StrictEq, pos_x, pos_x)).unwrap();
        assert!(matches!(c.def(e_r), Some(LOp::ConstBool(true))));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Cmp(BinOp::StrictEq, any_x, any_x)), None);
    }

    #[test]
    fn verified_i64_reductions_and_roundtrips() {
        let mut c = MockCtx::default();
        let a_ok = c.add_val(LTy::I64, None, Range::new(1.0, 1000.0));
        let b_ok = c.add_val(LTy::I64, None, Range::new(2.0, 1000.0));
        let a_zero = c.add_val(LTy::I64, None, Range::new(0.0, 10.0));
        let b_neg = c.add_val(LTy::I64, None, Range::new(-10.0, -1.0));
        let big = c.add_val(LTy::I64, None, Range::new(0.0, 9007199254740991.0));
        let fa = c.emit(LTy::F64, LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, a_ok)));
        let fb = c.emit(LTy::F64, LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, b_ok)));
        let fz = c.emit(LTy::F64, LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, a_zero)));
        let fn_ = c.emit(LTy::F64, LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, b_neg)));
        let fbig = c.emit(LTy::F64, LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, big)));

        // FAdd/FSub/FMul -> IntBin when bounds safe
        let r_add = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Add, fa, fb)).unwrap();
        assert!(matches!(c.def(r_add), Some(LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, inner))) if matches!(c.def(*inner), Some(LOp::Opt(OOp::IntBin(BinOp::Add, x, y))) if *x == a_ok && *y == b_ok)));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Add, fbig, fbig)), None);

        let r_sub = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Sub, fa, fb)).unwrap();
        assert!(matches!(c.def(r_sub), Some(LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, _)))));

        let r_mul = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, fa, fb)).unwrap();
        assert!(matches!(c.def(r_mul), Some(LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, _)))));
        // 0 * negative would produce -0.0 in JS, must NOT reduce to IntBin!
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Mul, fz, fn_)), None);

        // FLt -> IntCmp
        let r_lt = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Cmp(BinOp::Lt, fa, fb)).unwrap();
        assert!(matches!(c.def(r_lt), Some(LOp::Opt(OOp::IntCmp(BinOp::Lt, x, y))) if *x == a_ok && *y == b_ok));

        // Round-trips
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::Conv(LTy::F64, LTy::I64, fa))), Some(a_ok));
        let safe_f = c.add_val(LTy::F64, None, Range::new(-100.0, 100.0));
        let f2i = c.emit(LTy::I64, LOp::Opt(OOp::Conv(LTy::F64, LTy::I64, safe_f)));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::Conv(LTy::I64, LTy::F64, f2i))), Some(safe_f));

        let i32_v = c.add_val(LTy::I32, None, Range::I32);
        let i32_f = c.emit(LTy::F64, LOp::Opt(OOp::Conv(LTy::I32, LTy::F64, i32_v)));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::Conv(LTy::F64, LTy::I32, i32_f))), Some(i32_v));
    }

    #[test]
    fn verified_bitwise_and_toi32_rules() {
        let mut c = MockCtx::default();
        let f_i32 = c.add_val(LTy::F64, None, Range::I32);
        let f_i53 = c.add_val(LTy::F64, None, Range::new(0.0, 4_294_967_296.0));
        let f_any = c.add_val(LTy::F64, None, Range::ANY);
        let p0 = c.f64_const(0.0);
        let m1 = c.f64_const(-1.0);

        // F64 bitwise rules require is_i32 (except xor self and double bitor 0)
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitOr, f_i32, p0)), Some(f_i32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitOr, f_i53, p0)), None);
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitOr, f_any, p0)), None);
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitAnd, f_i32, m1)), Some(f_i32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitXor, f_i32, p0)), Some(f_i32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitAnd, f_i32, f_i32)), Some(f_i32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::Shl, f_i32, p0)), Some(f_i32));

        let x_self = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitXor, f_any, f_any)).unwrap();
        assert_eq!(c.const_f64_bits(x_self), Some(0.0_f64.to_bits()));

        let inner_or = c.emit(LTy::F64, LOp::F64Bin(BinOp::BitOr, f_any, p0));
        let dbl_or = lir_opt_verified::try_rewrite(&mut c, &LOp::F64Bin(BinOp::BitOr, inner_or, p0)).unwrap();
        assert!(matches!(c.def(dbl_or), Some(LOp::F64Bin(BinOp::BitOr, x, z)) if *x == f_any && *z == p0));

        // Lowered I32 BitBin rules
        let x32 = c.add_val(LTy::I32, None, Range::I32);
        let z32 = c.i32_const(0);
        let m1_32 = c.i32_const(-1);
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::BitBin(BinOp::BitOr, x32, z32))), Some(x32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::BitBin(BinOp::BitAnd, x32, m1_32))), Some(x32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::BitBin(BinOp::BitXor, x32, z32))), Some(x32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::BitBin(BinOp::BitAnd, x32, x32))), Some(x32));
        assert_eq!(lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::BitBin(BinOp::Shl, x32, z32))), Some(x32));
        let z_xor = lir_opt_verified::try_rewrite(&mut c, &LOp::Opt(OOp::BitBin(BinOp::BitXor, x32, x32))).unwrap();
        assert_eq!(c.const_i32(z_xor), Some(0));
    }
}
