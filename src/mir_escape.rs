//! Escape analysis for stack allocation (design-v2-ir.md §12.1).
//! The small read-only loop proof below is independent of the full analysis (`TSN_V2_OPT=stack`, off by default).
//!
//! Whole program, on the final MIR and predictions (after inlining), before the per-function stage:
//!   - every function gets a summary per parameter (index 0 = `this`, i + 1 = parameter i): NONE (the callee never lets the
//!     value outlive the call), RET (only through its result), ESC. Bottom-up by iteration to a fixpoint from NONE (recursion
//!     in a strongly connected set converges: summaries only rise). A call whose target is not proven = ESC for every operand.
//!   - an object literal (MIR NewObj predicted `NewLit`) is allocated on the stack when no value that may hold it escapes:
//!     its uses are only reads / writes of its own properties, strict comparisons, truthiness, being stored into another such
//!     literal that does not escape, and arguments of proven calls whose summary is NONE (RET: the call's result holds it too).
//!     It is never returned, thrown, yielded, awaited, stored into anything else (a parameter's object, a module variable, a
//!     cell, a closure), never given to a runtime function. In a loop, no value that may hold it is a block parameter (an
//!     object of the previous iteration is never alive when the slot is reused).
//!   - an array literal of at most MAX_ARR values (inline capacity arr_cap; growing moves its elements to the heap).
//!   - a class instance (`new C(...)` of a base class, NewInst) the same way, its constructor's `this` summary included.
//!   - generators and async functions: no stack allocation (their frame is on the heap); their parameters escape.
//! Anything not recognised is an escape (default deny). Mistakes are caught at run time under TSN2_VERIFY (tsn2_stk.h).
use super::hir::{BinOp, DeclId, Prim, UnOp};
use super::mir::{self, ClassOp, Func, Op, Term, ValId};
use super::predict::{FuncPred, IPred, Predictions};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

pub const NONE: u8 = 0;
pub const RET: u8 = 1;
pub const ESC: u8 = 2;
/// (a flag on NONE / RET) a property of it is read or written without a proven own data slot, or it is iterated: on a class
/// instance that may run one of its class's accessors / iterator with it as `this` (a literal / an array has none of its own)
pub const ACC: u8 = 4;

/// two summaries of one parameter joined
fn join(a: u8, b: u8) -> u8 {
    (a & 3).max(b & 3) | ((a | b) & ACC)
}
/// the largest object allocated on the stack: header + hc + 30 slots = 256 bytes (§12.1)
pub const MAX_CAP: u32 = 30;
/// array literals of up to this many values go on the stack
pub const MAX_ARR: usize = 16;

/// the inline element capacity of a stack array literal of n values: 8 (the `[]`-then-push arrays: 97 % end with at most 8,
/// REPORT-v2stack step 1 addendum), 16 for longer literals
pub fn arr_cap(n: usize) -> u32 {
    if n <= 8 { 8 } else { 16 }
}

/// A dense literal (including inlined rest) used exactly as `a.length` and
/// `a[i]` in a counted loop. Neither access can call a prototype getter:
/// the only entry starts at zero and the only back edge adds one to an
/// in-bounds index. No alias survives to observe reuse of the stack slot.
/// Two sites of at most 8 elements cost at most 2 * 128 aligned bytes.
pub fn stack_scans(f: &Func, p: &mut FuncPred) -> usize {
    if f.gk != super::hir::GenKind::None || p.dead_fn || !p.stack.is_empty()
        || !f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(&i.op, Op::NewArr(xs) if (1..=8).contains(&xs.len())))
    {
        return 0;
    }
    let mut defs = vec![None; f.tys.len()];
    let mut uses = vec![0usize; f.tys.len()];
    let mut incoming = vec![Vec::new(); f.blocks.len()];
    let mut count = |v: ValId| uses[v as usize] += 1;
    for (bi, b) in f.blocks.iter().enumerate() {
        for i in &b.insts {
            defs[i.dst as usize] = Some(&i.op);
            super::predict::for_each_operand(&i.op, &mut count);
        }
        match b.term {
            Term::Branch(v, ..) | Term::Return(v) | Term::Throw(v, ..) => count(v),
            Term::Jump(..) | Term::Unreachable => {}
            Term::Yield { .. } | Term::Await { .. } => return 0,
        }
        // Includes both instruction exceptions and explicit throws to a handler.
        for (t, args) in mir::edges(b) {
            args.iter().copied().for_each(&mut count);
            incoming[t as usize].push((bi, args));
        }
    }
    let def = |v: ValId| defs[v as usize];
    let mut dom = None;
    for (h, head) in f.blocks.iter().enumerate().skip(1) {
        let Term::Branch(test, yes, _, no, _) = head.term else { continue };
        let body = yes as usize;
        if yes == no || body == 0 || incoming[body].len() != 1 || incoming[h].len() != 2 {
            continue;
        }
        let Some(Op::Bin(BinOp::Lt, i, len)) = def(test) else { continue };
        let Some(Op::GetProp(a, key)) = def(*len) else { continue };
        let Some(Op::NewArr(xs)) = def(*a) else { continue };
        let Some(slot) = head.params.iter().position(|v| v == i) else { continue };
        if key != "length" || !(1..=8).contains(&xs.len()) || uses[*a as usize] != 2
            || p.insts.contains_key(a) || !head.insts.iter().any(|op| op.dst == test)
            || !f.blocks[body].insts.iter().any(|op| matches!(&op.op, Op::GetElem(o, k) if o == a && k == i))
        {
            continue;
        }
        let dom = dom.get_or_insert_with(|| super::predict::Dom::new(f));
        let (mut seed, mut step) = (false, false);
        for &(from, args) in &incoming[h] {
            let Some(&v) = args.get(slot) else { continue };
            if !matches!(f.blocks[from].term, Term::Jump(t, _) if t as usize == h) {
                continue;
            }
            if matches!(def(v), Some(Op::Const(mir::Const::Num(x))) if *x == 0.0) {
                seed = true;
            } else if dom.dominates(body, from) {
                step = match def(v) {
                    Some(Op::Unary(UnOp::Inc, n)) => matches!(def(*n), Some(Op::Unary(UnOp::ToNumeric, x)) if x == i),
                    Some(Op::Bin(BinOp::Add, x, one)) if x == i => matches!(def(*one), Some(Op::Const(mir::Const::Num(x))) if *x == 1.0),
                    _ => false,
                };
            }
        }
        if seed && step {
            p.stack.insert(*a, 4 + arr_cap(xs.len()));
            if p.stack.len() == 2 {
                break;
            }
        }
    }
    p.stack.len()
}

/// what a use of a value does with it
#[derive(Clone, Copy)]
enum U<'a> {
    /// nothing that outlives the frame
    Ok,
    /// (why: TSN_V2_STACK_WHY)
    Esc(&'a str),
    /// returned
    Ret,
    /// the value is now also `ValId` (block argument → parameter, a type check's result)
    Copy(ValId),
    /// a property of it is read into `ValId` (what was stored into it comes out there)
    Load(ValId, Key<'a>),
    /// stored into the object `ValId` holds
    Store(ValId, Key<'a>),
    /// what it holds is exposed (its elements copied into a new array)
    Expose,
    /// a property access without a proven own data slot (ACC)
    Acc,
    /// argument `i` (0 = this) of a call of `d`, whose result is `ValId`
    Arg(DeclId, usize, ValId),
}

struct Callee {
    nparams: usize,
    /// a constructor's instances' inline capacity (rt/tsn2_class.h tsn2_inst_cap of a base class)
    inst_cap: u32,
    rest: bool,
    resumable: bool,
}

/// an Arg whose call result is not a value of the function (it goes into a new heap array): RET is an escape
const NORES: ValId = ValId::MAX;

/// the property a load / store names (None: computed, any)
type Key<'a> = Option<&'a str>;

fn may_alias(a: Key, b: Key) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// the proven target of a call instruction (predictions)
fn target(p: Option<&FuncPred>, dst: ValId) -> Option<DeclId> {
    match p?.insts.get(&dst)? {
        IPred::Direct(d) | IPred::DirectMaybe(d) => Some(*d),
        _ => None,
    }
}

/// every use of every value of `f`; the values that are copies of others (block parameters, checks) with their sources
fn uses<'a>(f: &'a Func, p: Option<&FuncPred>) -> (FxHashMap<ValId, Vec<U<'a>>>, FxHashMap<ValId, Vec<ValId>>) {
    let mut u: FxHashMap<ValId, Vec<U<'a>>> = FxHashMap::default();
    let mut src: FxHashMap<ValId, Vec<ValId>> = FxHashMap::default();
    let mut add = |v: ValId, k: U<'a>| {
        if let U::Copy(y) = k {
            src.entry(y).or_default().push(v);
        }
        u.entry(v).or_default().push(k)
    };
    // lir_iter.rs: the first ITER_HERE iteration records of a function that is not resumable are in its C frame
    let here: FxHashSet<ValId> = if f.gk == super::hir::GenKind::None {
        f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(i.op, Op::Prim(Prim::GetIterator | Prim::ForInKeys, _))).take(super::lir_iter::MAX as usize).map(|i| i.dst).collect()
    } else {
        FxHashSet::default()
    };
    const BUILTIN: &[&str] = &["Array", "Object", "Map", "Set", "WeakMap", "WeakSet", "Date", "RegExp", "Error", "TypeError", "RangeError", "Promise", "ArrayBuffer", "DataView", "Uint8Array", "Int8Array", "Uint16Array", "Int16Array", "Uint32Array", "Int32Array", "Float32Array", "Float64Array", "Uint8ClampedArray", "BigInt64Array", "BigUint64Array", "Function", "String", "Number", "Boolean"];
    let builtin: FxHashSet<ValId> = f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(&i.op, Op::Global(g) if BUILTIN.contains(&g.as_str()))).map(|i| i.dst).collect();
    for b in &f.blocks {
        for i in &b.insts {
            let d = i.dst;
            // (an own data slot of a class instance: no accessor of its class runs)
            let proven = matches!(p.and_then(|p| p.insts.get(&d)), Some(IPred::InstSlot(_, _, true)));
            match &i.op {
                Op::GetProp(o, k) | Op::LoadMethod(o, k) => {
                    add(*o, U::Load(d, Some(k.as_str())));
                    if !proven {
                        add(*o, U::Acc);
                    }
                }
                Op::Truthy(o) | Op::IsNullish(o) | Op::Unary(UnOp::Not | UnOp::Typeof, o) => add(*o, U::Ok),
                Op::GetElem(o, k) | Op::LoadMethodElem(o, k) => {
                    add(*o, U::Load(d, None));
                    add(*o, U::Acc);
                    add(*k, U::Esc("key"));
                }
                Op::SetProp(o, k, v) => {
                    add(*o, if proven { U::Ok } else { U::Acc });
                    add(*v, if k == "__proto__" { U::Esc("__proto__") } else { U::Store(*o, Some(k.as_str())) });
                }
                Op::SetElem(o, k, v) => {
                    add(*o, U::Acc);
                    add(*k, U::Esc("key"));
                    add(*v, U::Store(*o, None));
                }
                // (a prototype is held by the hidden class: shared, on the heap)
                Op::NewArr(xs) => xs.iter().for_each(|x| add(*x, U::Store(d, None))),
                // the record of for-of / for-in / array destructuring in the C frame (lir_iter.rs: the first ITER_HERE of a
                // function that is not resumable): it holds the iterated object; steps read its elements
                // (for-in keys of an object that is not a plain one of a class without enumerable prototype keys go into a heap
                // record: tsn2_syn.h tsn2_forin_keys_at)
                Op::Prim(Prim::GetIterator, xs) if xs.len() == 1 && here.contains(&d) => {
                    add(xs[0], U::Copy(d));
                    add(xs[0], U::Acc);
                }
                Op::Prim(Prim::IterStep | Prim::ForInStep | Prim::IterClose | Prim::IterCloseQuiet, xs) if xs.len() == 1 => add(xs[0], U::Ok),
                Op::Prim(Prim::IterValue | Prim::IterNextOrUndef, xs) if xs.len() == 1 => add(xs[0], U::Load(d, None)),
                // (the rest of the values go into a new array)
                Op::Prim(Prim::IterRest, xs) if xs.len() == 1 => add(xs[0], U::Expose),
                // OrdinaryHasInstance: reads the prototype chain (a builtin constructor has no own Symbol.hasInstance)
                Op::Bin(BinOp::InstanceOf, a, b) if builtin.contains(b) => {
                    add(*a, U::Ok);
                    add(*b, U::Esc("instanceof"));
                }
                // `a.push(x)` on a proven array (Array.prototype.push itself): x is stored into a
                Op::CallMethod(o, _, xs, m) if xs.len() == 1 && matches!(p.and_then(|p| p.insts.get(&d)), Some(IPred::ArrPush)) => {
                    m.iter().for_each(|x| add(*x, U::Esc("method")));
                    add(*o, U::Ok);
                    add(xs[0], U::Store(*o, None));
                }
                // `a.forEach(cb)` / map / filter / reduce on a proven array (IPred::ArrIter: a loop calling cb's direct entry with
                // (element, index, a), reduce (acc, element, index, a)): a is the callback's last argument, the elements its
                // first / second (what the array holds: `called`); the callback and an initial value escape
                Op::CallMethod(o, k, xs, m) if matches!(p.and_then(|p| p.insts.get(&d)), Some(IPred::ArrIter(_))) => {
                    let Some(IPred::ArrIter(c)) = p.and_then(|p| p.insts.get(&d)) else { unreachable!() };
                    // (the callback: only called, by its direct entry with its environment; reduce's initial value escapes)
                    m.iter().chain(&xs[1..]).for_each(|x| add(*x, U::Esc("arriter-arg")));
                    add(xs[0], U::Ok);
                    add(*o, U::Arg(*c, if k == "reduce" { 4 } else { 3 }, NORES));
                }
                Op::NewObj(ks, vs) => ks.iter().zip(vs).for_each(|(k, v)| add(*v, if k == "__proto__" { U::Esc("__proto__") } else { U::Store(d, Some(k.as_str())) })),
                Op::TypeChk(x, _) => add(*x, U::Copy(d)),
                // (a cell itself: read and written here; what is stored into it escapes)
                Op::LoadCell(c) => add(*c, U::Ok),
                Op::StoreCell(c, v) => {
                    add(*c, U::Ok);
                    add(*v, U::Esc("cell (captured)"));
                }
                // class fields: CreateDataProperty on the object (no setter runs); private names
                Op::Class(op @ (ClassOp::DefineField | ClassOp::PrivSet(_) | ClassOp::PrivAdd { method: false, .. }), xs) if xs.len() == 3 => {
                    add(xs[0], if matches!(op, ClassOp::PrivSet(_)) { U::Acc } else { U::Ok });
                    add(xs[1], U::Esc("key"));
                    add(xs[2], U::Store(xs[0], None));
                }
                Op::Class(ClassOp::PrivGet(_), xs) if xs.len() == 2 => {
                    add(xs[0], U::Load(d, None));
                    add(xs[0], U::Acc);
                    add(xs[1], U::Esc("key"));
                }
                Op::Class(ClassOp::CheckThis, xs) if xs.len() == 1 => add(xs[0], U::Copy(d)),
                Op::Prim(Prim::RequireObjectCoercible, xs) if xs.len() == 1 => add(xs[0], U::Copy(d)),
                Op::Bin(BinOp::StrictEq | BinOp::StrictNe, a, b) => {
                    add(*a, U::Ok);
                    add(*b, U::Ok);
                }
                Op::CallDirect(t, xs) => xs.iter().enumerate().for_each(|(k, x)| add(*x, U::Arg(*t, k + 1, d))),
                // (calling a function hands it only its environment: its own object is not reachable from its body but
                // through a cell holding it, which is a store)
                Op::Call(fv, t, xs) => {
                    add(*fv, U::Ok);
                    match target(p, d) {
                        Some(c) => {
                            add(*t, U::Arg(c, 0, d));
                            xs.iter().enumerate().for_each(|(k, x)| add(*x, U::Arg(c, k + 1, d)));
                        }
                        None => std::iter::once(t).chain(xs).for_each(|x| add(*x, U::Esc("call:unknown"))),
                    }
                }
                // `new C(...)` of a base class allocated here (NewInst): the instance is the constructor's `this`
                Op::Construct(fv, xs, nt, _) if matches!(p.and_then(|p| p.insts.get(&d)), Some(IPred::NewInst(..))) => {
                    let Some(IPred::NewInst(c, _)) = p.and_then(|p| p.insts.get(&d)) else { unreachable!() };
                    add(*fv, U::Esc("callee"));
                    add(*nt, U::Esc("newtarget"));
                    add(d, U::Arg(*c, 0, d));
                    xs.iter().enumerate().for_each(|(k, x)| add(*x, U::Arg(*c, k + 1, d)));
                }
                Op::CallMethod(o, mk, xs, m) => {
                    m.iter().for_each(|x| add(*x, U::Esc("method")));
                    match target(p, d) {
                        Some(c) => {
                            add(*o, U::Arg(c, 0, d));
                            xs.iter().enumerate().for_each(|(k, x)| add(*x, U::Arg(c, k + 1, d)));
                        }
                        None => std::iter::once(o).chain(xs).for_each(|x| add(*x, U::Esc(mk.as_str()))),
                    }
                }
                op => super::predict::operands(op).into_iter().for_each(|x| add(x, U::Esc(op_name(op)))),
            }
        }
        match &b.term {
            Term::Return(x) => add(*x, U::Ret),
            Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } => add(*x, U::Esc("throw/yield/await")),
            Term::Branch(c, ..) => add(*c, U::Ok),
            Term::Jump(..) | Term::Unreachable => {}
        }
        for (t, args) in mir::edges(b) {
            for (k, &a) in args.iter().enumerate() {
                match f.blocks[t as usize].params.get(k) {
                    Some(&prm) => add(a, U::Copy(prm)),
                    None => add(a, U::Esc("edge")),
                }
            }
        }
    }
    (u, src)
}

/// an operation's name (TSN_V2_STACK_WHY)
fn op_name(op: &Op) -> &'static str {
    match op {
        Op::Unary(..) => "unary",
        Op::Bin(..) => "binary op",
        Op::ToNum(_) | Op::ToStr(_) => "to number/string",
        Op::StoreModVar(..) => "module variable",
        Op::Builtin(..) => "builtin",
        Op::Native(..) => "native",
        Op::NewArr(_) => "array",
        Op::NewCell(_) | Op::StoreCell(..) => "cell (captured)",
        Op::MakeClosure(..) => "closure",
        Op::Construct(..) => "new",
        Op::CallMethodElem(..) => "o[k](...)",
        Op::Class(..) => "class op",
        Op::Prim(p, _) => match p {
            Prim::RequireObjectCoercible => "prim:require",
            _ => "prim (destructuring / spread / iteration)",
        },
        Op::DelegateIter(_) | Op::DelegateStep(..) => "yield*",
        _ => "other op",
    }
}

/// the blocks on a cycle of the CFG
fn cyclic(f: &Func) -> Vec<bool> {
    let n = f.blocks.len();
    let succ: Vec<Vec<usize>> = f.blocks.iter().map(|b| mir::edges(b).into_iter().map(|(t, _)| t as usize).collect()).collect();
    (0..n)
        .map(|s| {
            let mut seen = vec![false; n];
            let mut st: Vec<usize> = succ[s].clone();
            while let Some(x) = st.pop() {
                if x == s {
                    return true;
                }
                if !std::mem::replace(&mut seen[x], true) {
                    st.extend(succ[x].iter().copied());
                }
            }
            false
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum K {
    /// parameter i (0 = this): its summary
    Param(usize),
    /// an object literal / class instance that may go on the stack (its slots)
    /// (true: a class instance: ACC escapes)
    Site(u32, bool),
    /// a scalar-replaced literal (predictions): only a container
    Sr,
    /// the result of a proven call of a fresh factory (`Fresh`): could the caller hold the object (caller allocation)
    Call(DeclId),
    /// (TSN_V2_STACK_WHY) a closure (MakeClosure) / a cell (NewCell): could it be on the stack (step 3 estimate)
    Fn,
}

/// a function whose one returned literal escapes only by being returned (its site, block, slots)
type Fresh = FxHashMap<DeclId, (ValId, usize, u32)>;

/// what one function's analysis gives
struct Res {
    sum: Vec<u8>,
    sites: BTreeMap<ValId, u32>,
    /// its fresh literal (Fresh)
    fresh: Option<(ValId, usize, u32)>,
    /// its proven calls of fresh factories: whether this caller could hold the result
    calls: Vec<(DeclId, bool)>,
}

/// what may happen to one root (a parameter, `this`, a literal) through the values that may hold it
#[derive(Default)]
struct R<'a> {
    esc: bool,
    ret: bool,
    /// some value holding it is a block parameter
    phi: bool,
    /// passed to a call (its contents are exposed to the callee)
    called: bool,
    /// ACC
    acc: bool,
    /// the values holding it
    held: FxHashSet<ValId>,
    /// containers it is stored into
    stores: Vec<(ValId, Key<'a>)>,
    /// the first escaping use (TSN_V2_STACK_WHY)
    why: Option<&'a str>,
    /// values read out of it
    loads: Vec<(ValId, Key<'a>)>,
}

/// One function: its parameters' summaries and its stack sites, given the callees' summaries.
fn analyze(f: &Func, p: Option<&FuncPred>, summ: &FxHashMap<DeclId, Vec<u8>>, callees: &FxHashMap<DeclId, Callee>, want_sites: bool, fresh: Option<&Fresh>) -> Res {
    let np = f.nparams as usize + 1;
    let none = |sum: Vec<u8>| Res { sum, sites: BTreeMap::new(), fresh: None, calls: Vec::new() };
    if f.gk != super::hir::GenKind::None {
        return none(vec![ESC; np]);
    }
    // roots: parameters / this (summary index), literals (stack candidates), scalar-replaced literals (containers only)
    let mut roots: Vec<(ValId, K, usize)> = Vec::new(); // (value, kind, block)
    for (bi, b) in f.blocks.iter().enumerate() {
        for i in &b.insts {
            match (&i.op, p.and_then(|p| p.insts.get(&i.dst))) {
                (Op::This, _) => roots.push((i.dst, K::Param(0), bi)),
                (Op::Param(k), _) => roots.push((i.dst, K::Param(*k as usize + 1), bi)),
                (Op::NewObj(keys, _), Some(IPred::NewLit(sh))) if want_sites && sh.cap <= MAX_CAP && sh.keys.len() == keys.len() && !p.is_some_and(|p| p.dead_fn) => roots.push((i.dst, K::Site(sh.cap, false), bi)),
                (Op::NewObj(..), Some(IPred::SrNew)) => roots.push((i.dst, K::Sr, bi)),
                (Op::NewArr(xs), None) if want_sites && xs.len() <= MAX_ARR && !p.is_some_and(|p| p.dead_fn) => roots.push((i.dst, K::Site(4 + arr_cap(xs.len()), false), bi)),
                (Op::Construct(..), Some(IPred::NewInst(c, _))) if want_sites && callees.get(c).is_some_and(|c| c.inst_cap <= MAX_CAP) && !p.is_some_and(|p| p.dead_fn) => roots.push((i.dst, K::Site(callees[c].inst_cap, true), bi)),
                (Op::MakeClosure(..) | Op::NewCell(_), _) if fresh.is_some() => roots.push((i.dst, K::Fn, bi)),
                (Op::CallDirect(t, _), _) if fresh.is_some_and(|fr| fr.contains_key(t)) => roots.push((i.dst, K::Call(*t), bi)),
                (Op::Call(..) | Op::CallMethod(..), _) if let Some(t) = target(p, i.dst) && fresh.is_some_and(|fr| fr.contains_key(&t)) => roots.push((i.dst, K::Call(t), bi)),
                _ => {}
            }
        }
    }
    if roots.is_empty() {
        return none(vec![NONE; np]);
    }
    let (us, src) = uses(f, p);
    // (a fresh call's result is no candidate: no container for others, its own result decided apart)
    let cand = |ri: usize| !matches!(roots[ri].1, K::Param(_) | K::Call(_) | K::Fn);
    let cands: FxHashSet<ValId> = roots.iter().filter(|r| !matches!(r.1, K::Param(_) | K::Call(_) | K::Fn)).map(|r| r.0).collect();
    // values that can only hold literals of this function (candidates or copies of them): the greatest fixpoint
    let mut pure: FxHashSet<ValId> = src.keys().copied().collect();
    loop {
        let bad: Vec<ValId> = pure.iter().copied().filter(|v| src[v].iter().any(|s| !cands.contains(s) && !pure.contains(s))).collect();
        if bad.is_empty() {
            break;
        }
        bad.iter().for_each(|v| {
            pure.remove(v);
        });
    }
    pure.extend(cands.iter().copied());
    let arg_summary = |c: DeclId, k: usize| -> u8 {
        let Some(ce) = callees.get(&c) else { return ESC };
        if ce.resumable || (ce.rest && k >= ce.nparams) {
            return ESC;
        }
        if k > ce.nparams {
            return NONE; // an argument no parameter receives (a function reading `arguments` has a rest parameter)
        }
        summ.get(&c).and_then(|s| s.get(k)).copied().unwrap_or(ESC)
    };
    let params: FxHashSet<ValId> = f.blocks.iter().flat_map(|b| b.params.iter().copied()).collect();
    // each root from its own value and what comes out of the containers it is stored into, to a fixpoint
    let mut starts: Vec<FxHashSet<ValId>> = roots.iter().map(|r| std::iter::once(r.0).collect()).collect();
    let mut rs: Vec<R>;
    let mut out: Vec<bool>;
    let cyc = if cands.is_empty() { vec![false; f.blocks.len()] } else { cyclic(f) };
    let mut round = 0;
    loop {
        round += 1;
        rs = starts
            .iter()
            .map(|st| {
                let mut r = R::default();
                let mut wl: Vec<ValId> = st.iter().copied().collect();
                while let Some(x) = wl.pop() {
                    if !r.held.insert(x) {
                        continue;
                    }
                    r.phi |= params.contains(&x);
                    for u in us.get(&x).map(|v| v.as_slice()).unwrap_or(&[]) {
                        match *u {
                            U::Ok => {}
                            U::Esc(w) => {
                                r.esc = true;
                                r.why.get_or_insert(w);
                            }
                            U::Ret => r.ret = true,
                            U::Copy(y) => wl.push(y),
                            U::Load(y, k) => r.loads.push((y, k)),
                            U::Store(c, k) => r.stores.push((c, k)),
                            U::Expose => r.called = true,
                            U::Acc => r.acc = true,
                            U::Arg(c, k, res) => {
                                r.called = true;
                                let s = arg_summary(c, k);
                                r.acc |= s & ACC != 0;
                                match s & 3 {
                                    NONE => {}
                                    RET if res != NORES => wl.push(res),
                                    _ => {
                                        r.esc = true;
                                        r.why.get_or_insert(if callees.contains_key(&c) { "arg:escapes in callee" } else { "arg:no callee" });
                                    }
                                }
                            }
                        }
                    }
                }
                r
            })
            .collect();
        // roots that may hold each value
        let mut holds: FxHashMap<ValId, Vec<usize>> = FxHashMap::default();
        for (ri, r) in rs.iter().enumerate() {
            for &v in &r.held {
                holds.entry(v).or_default().push(ri);
            }
        }
        // escapes: a candidate also when returned; stored: unless every container is a candidate (that does not escape,
        // is not given to a call, holds only literals of this function), and then it comes out of the container's loads
        out = rs.iter().enumerate().map(|(ri, r)| r.esc || (cand(ri) && r.ret) || (r.acc && matches!(roots[ri].1, K::Site(_, true)))).collect();
        let mut grew = false;
        loop {
            let mut changed = false;
            for ri in 0..rs.len() {
                if out[ri] {
                    continue;
                }
                let bad = rs[ri].stores.iter().any(|(c, _)| !pure.contains(c) || holds.get(c).is_none_or(|cs| cs.iter().any(|&ci| !cand(ci) || out[ci] || rs[ci].ret || rs[ci].called)));
                // in a loop: only into containers made in the same block (so the same iteration) and never carried to the next
                let bad = bad || (cand(ri) && cyc[roots[ri].2] && rs[ri].stores.iter().any(|(c, _)| holds.get(c).is_none_or(|cs| cs.iter().any(|&ci| rs[ci].phi || roots[ci].2 != roots[ri].2))));
                if bad {
                    out[ri] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for ri in 0..rs.len() {
            if out[ri] {
                continue;
            }
            for &(c, sk) in &rs[ri].stores {
                for &ci in holds.get(&c).map(|v| v.as_slice()).unwrap_or(&[]) {
                    for &(l, lk) in &rs[ci].loads {
                        if may_alias(sk, lk) {
                            grew |= starts[ri].insert(l);
                        }
                    }
                }
            }
        }
        if !grew || round > 16 {
            if grew {
                out.iter_mut().for_each(|o| *o = true);
            }
            break;
        }
    }
    if want_sites && std::env::var("TSN_V2_ESCDBG").is_ok_and(|n| n == f.name) {
        for (ri, r) in rs.iter().enumerate() {
            eprintln!("escdbg {} v{} {:?}: out {} esc {} ret {} phi {} called {} stores {:?} loads {:?} cyc {}", f.name, roots[ri].0, matches!(roots[ri].1, K::Site(..)), out[ri], r.esc, r.ret, r.phi, r.called, r.stores, r.loads, cyc[roots[ri].2]);
        }
    }
    let mut sum = vec![NONE; np];
    for (ri, &(_, k, _)) in roots.iter().enumerate() {
        if let K::Param(k) = k
            && k < np
        {
            let s = if out[ri] { ESC } else if rs[ri].ret { RET } else { NONE };
            sum[k] = join(sum[k], s | if rs[ri].acc { ACC } else { 0 });
        }
    }
    let mut sites = BTreeMap::new();
    if want_sites {
        for (ri, &(v, k, bi)) in roots.iter().enumerate() {
            // TSN_V2_STACK_UNSAFE=1: every candidate, escaping or not (only to test the TSN2_VERIFY net: tests/v2 stack_verify)
            if let K::Site(cap, _) = k
                && ((!out[ri] && !(cyc[bi] && rs[ri].phi)) || std::env::var_os("TSN_V2_STACK_UNSAFE").is_some()) {
                sites.insert(v, cap);
            }
        }
    }
    // (TSN_V2_STACK_WHY: caller allocation, how much it could take) the one literal that escapes only by being returned
    let rets: Vec<usize> = (0..roots.len()).filter(|&ri| matches!(roots[ri].1, K::Site(_, false)) && !rs[ri].esc && rs[ri].ret && rs[ri].stores.is_empty() && !(cyc[roots[ri].2] && rs[ri].phi)).collect();
    let fresh_of = if rets.len() == 1 && let K::Site(cap, _) = roots[rets[0]].1 { Some((roots[rets[0]].0, roots[rets[0]].2, cap)) } else { None };
    let calls: Vec<(DeclId, bool)> = roots.iter().enumerate().filter_map(|(ri, r)| if let K::Call(t) = r.1 { Some((t, !out[ri] && !rs[ri].ret && !(cyc[r.2] && rs[ri].phi))) } else { None }).collect();
    if want_sites && fresh.is_some() {
        // (a fresh factory's literal: by its callers, run)
        let fr = fresh.and_then(|fr| fr.get(&f.id)).map(|x| x.0);
        why(f, &roots.iter().enumerate().filter(|(_, r)| matches!(r.1, K::Site(..) | K::Fn) && Some(r.0) != fr).map(|(ri, r)| {
            let w = if sites.contains_key(&r.0) || (matches!(r.1, K::Fn) && !out[ri] && !rs[ri].ret && !(cyc[r.2] && rs[ri].phi)) {
                "stack"
            } else if !out[ri] && !rs[ri].ret {
                "carried to the next iteration"
            } else if rs[ri].esc {
                rs[ri].why.unwrap_or("?")
            } else if rs[ri].ret {
                "returned"
            } else if rs[ri].acc && matches!(r.1, K::Site(_, true)) {
                "instance: a property not a proven own slot (an accessor may run)"
            } else {
                "stored into an object that escapes / unknown"
            };
            (r.0, r.2, w)
        }).collect::<Vec<_>>());
    }
    Res { sum, sites, fresh: fresh_of, calls }
}

/// TSN_V2_STACK_WHY: one line per candidate site, `v2 stackwhy <file>:<line>:<function> <kind> <reason>` (stderr)
fn why(f: &Func, rs: &[(ValId, usize, &str)]) {
    // (a bare name: a method call whose target is not proven)
    for &(v, bi, w) in rs {
        let b = &f.blocks[bi];
        let Some(j) = b.insts.iter().position(|i| i.dst == v) else { continue };
        let loc = b.insts[..=j].iter().rev().find_map(|i| f.locs.iter().find(|l| l.off == i.src && i.src != u32::MAX));
        let kind = match b.insts[j].op {
            Op::NewArr(_) => "arr",
            Op::MakeClosure(..) => "fn",
            Op::NewCell(_) => "cell",
            Op::Construct(..) => "new",
            _ => "lit",
        };
        let file = loc.or(f.locs.first()).map_or("?", |l| l.url.rsplit('/').next().unwrap_or("?"));
        eprintln!("v2 stackwhy\t{}:{}:{}\t{kind}\t{w}", file, loc.map_or(0, |l| l.line), f.name);
    }
}

/// Summaries to a fixpoint, then the stack sites of every function (into its predictions). Returns (sites, functions).
pub fn run(funcs: &[Func], preds: &mut Predictions) -> (usize, usize) {
    let callees: FxHashMap<DeclId, Callee> = funcs.iter().map(|f| (f.id, Callee { nparams: f.nparams as usize, inst_cap: f.inst_hint.clamp(4, 64), rest: f.rest, resumable: f.gk != super::hir::GenKind::None })).collect();
    let mut summ: FxHashMap<DeclId, Vec<u8>> = funcs.iter().map(|f| (f.id, vec![NONE; f.nparams as usize + 1])).collect();
    for _round in 0..64 {
        let next: Vec<(DeclId, Vec<u8>)> = funcs.par_iter().map(|f| (f.id, analyze(f, preds.funcs.get(&f.id), &summ, &callees, false, None).sum)).collect();
        let mut changed = false;
        for (d, s) in next {
            let e = summ.get_mut(&d).unwrap();
            for (a, b) in e.iter_mut().zip(s) {
                if join(*a, b) != *a {
                    *a = join(*a, b);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
        if _round == 63 {
            // (no fixpoint: everything escapes)
            summ.values_mut().for_each(|s| s.iter_mut().for_each(|x| *x = ESC | ACC));
        }
    }
    let res: Vec<(DeclId, Res)> = funcs.par_iter().map(|f| (f.id, analyze(f, preds.funcs.get(&f.id), &summ, &callees, true, None))).collect();
    // TSN_V2_STACK_WHY: the fresh factories, and again with their proven calls' results as candidates
    let res = if std::env::var_os("TSN_V2_STACK_WHY").is_some() {
        let fresh: Fresh = res.iter().filter_map(|(d, r)| r.fresh.map(|x| (*d, x))).collect();
        let res: Vec<(DeclId, Res)> = funcs.par_iter().map(|f| (f.id, analyze(f, preds.funcs.get(&f.id), &summ, &callees, true, Some(&fresh)))).collect();
        let mut by: FxHashMap<DeclId, (usize, usize)> = FxHashMap::default();
        for (_, r) in &res {
            for &(t, ok) in &r.calls {
                let e = by.entry(t).or_default();
                e.0 += ok as usize;
                e.1 += 1;
            }
        }
        for f in funcs {
            if let Some(&(v, bi, _)) = fresh.get(&f.id) {
                let (k, n) = by.get(&f.id).copied().unwrap_or_default();
                let w = if n == 0 { "fresh: no proven call" } else if k == n { "fresh: every proven call's caller holds it" } else if k > 0 { "fresh: some proven calls' callers hold it" } else { "fresh: no proven call's caller holds it" };
                why(f, &[(v, bi, w)]);
            }
        }
        res
    } else {
        res
    };
    let sites: Vec<(DeclId, BTreeMap<ValId, u32>)> = res.into_iter().map(|(d, r)| (d, r.sites)).collect();
    let (mut n, mut nf) = (0, 0);
    for (d, s) in sites {
        if s.is_empty() {
            continue;
        }
        if let Some(p) = preds.funcs.get_mut(&d) {
            n += s.len();
            nf += 1;
            p.stack = s;
        }
    }
    if std::env::var("TSN_V2_STATS").is_ok_and(|v| v == "stack") {
        for f in funcs {
            if let Some(p) = preds.funcs.get(&f.id) {
                for v in p.stack.keys() {
                    eprintln!("v2 stack: {} v{v}", f.name);
                }
            }
            eprintln!("v2 stack summary: {} {:?}", f.name, summ.get(&f.id));
        }
    }
    (n, nf)
}
