//! Scalarize fresh, fixed-size aggregates after ordinary MIR inlining.
//! The planner proposes a set of slots. A separate walk in mir_temps_check
//! must account for *every* use of the original reference before we commit.
//! There is no global scratch buffer, pointer borrowing or runtime registry.
use super::hir::{DeclId, GenKind, Module};
use super::mir::{self, ClassOp, Const, Func, Inst, Op, Term, ValId};
use super::predict::{self, FuncPred, IPred, Rep};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

#[path = "mir_temps_check.rs"]
mod check;
#[path = "mir_optional.rs"]
mod optional;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Array, Record, F32, F64, OptionalRecord, IterArray, Getter, BorrowArray, GuardedArray, LocalSet, PartialArray, PartialRecord }

pub fn on() -> bool {
    !std::env::var("TSN_V2_NO_TEMP").is_ok_and(|v| v == "1")
}

type Builtins = FxHashMap<DeclId, Kind>;

// Accept only the initialized, compiler-supplied bytes module's own class
// bindings. A spelling, a user's type annotation or an inferred element kind
// alone says nothing about side effects in a constructor.
pub fn builtins(mods: &[Module], fs: &[Func]) -> Builtins {
    let mut result = Builtins::default();
    let Some(m) = mods.iter().find(|m| m.url == "tsn:/lib/node/internal/bytes.ts") else { return result };
    let init = super::hir::init_id(&m.path);
    let Some(f) = fs.iter().find(|f| f.id == init) else { return result };
    let defs: FxHashMap<_, _> = f.blocks.iter().flat_map(|b| &b.insts).map(|i| (i.dst, &i.op)).collect();
    for op in defs.values() {
        let Op::StoreModVar(d, class) = op else { continue };
        let Some(Op::Class(ClassOp::MakeClass { derived: true }, args)) = defs.get(class) else { continue };
        let Some(Op::MakeClosure(ctor, _)) = args.first().and_then(|v| defs.get(v)) else { continue };
        let Some(c) = fs.iter().find(|c| c.id == *ctor) else { continue };
        let kind = match c.name.as_str() {
            "Float32Array" => Kind::F32,
            "Float64Array" => Kind::F64,
            _ => continue,
        };
        if c.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(&i.op, Op::Native(n, _) if n == "__tsn2_ta_new")) {
            result.insert(*d, kind);
        }
    }
    let mut seen = FxHashSet::default();
    for i in fs.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
        if let Op::StoreModVar(d, _) = i.op && result.contains_key(&d) && !seen.insert(d) {
            result.remove(&d);
        }
    }
    result
}

#[derive(Clone, Debug)]
pub struct Note {
    pub site: u32,
    pub at: u32,
    pub depth: u32,
    pub kind: Kind,
    pub reason: Option<&'static str>,
}

#[derive(Debug)]
struct Plan {
    root: ValId,
    kind: Kind,
    len: usize,
    uses: BTreeMap<ValId, IPred>,
}

fn number(p: &FuncPred, v: ValId) -> bool {
    matches!(p.reps[v as usize], Rep::F64 | Rep::I32 | Rep::I64)
}

fn blocked(op: &Op) -> &'static str {
    match op {
        Op::StoreModVar(..) => "a module variable can retain the reference",
        Op::MakeClosure(..) | Op::NewCell(..) | Op::StoreCell(..) => "a closure or shared cell can retain the reference",
        Op::Call(..) | Op::CallDirect(..) | Op::CallMethod(..) | Op::CallMethodElem(..) | Op::Native(..) =>
            "the call may retain or inspect the reference",
        Op::SetProp(..) | Op::SetElem(..) | Op::NewObj(..) | Op::NewArr(..) =>
            "the reference may be stored in another object",
        _ => "this use may observe object identity or invoke user code",
    }
}

fn propose(root: &Inst, kind: Kind, len: usize, defs: &[Option<&Inst>], users: &[&Inst],
           p: &FuncPred) -> Result<Plan, (u32, &'static str)> {
    let v = root.dst;
    let mut plan = Plan { root: v, kind, len, uses: BTreeMap::new() };
    let key = |k: &str| match &root.op {
        Op::NewObj(keys, _) => keys.iter().position(|x| x == k),
        Op::NewArr(_) => (0..len).find(|j| j.to_string() == k),
        _ => None,
    };
    let index = |k: ValId| match &defs[k as usize]?.op {
        Op::Const(Const::Num(x)) if kind != Kind::Record && *x >= 0.0 && *x < len as f64 && x.trunc() == *x => Some(*x as usize),
        Op::Const(Const::Str(s)) => key(s),
        _ => None,
    };
    let mut reads = 0;
    for &i in users {
        if kind == Kind::Array && matches!(&i.op, Op::GetProp(o, k) if *o == v && k == "length") {
            plan.uses.insert(i.dst, IPred::TempLength(len as u32));
            reads += 1;
            continue;
        }
        let (slot, write) = match &i.op {
            Op::GetElem(o, k) if *o == v => (index(*k), None),
            Op::SetElem(o, k, x) if *o == v => (index(*k), Some(*x)),
            Op::GetProp(o, k) if *o == v => (key(k), None),
            Op::SetProp(o, k, x) if *o == v => (key(k), Some(*x)),
            Op::Truthy(o) | Op::IsNullish(o) if *o == v => {
                plan.uses.insert(i.dst, IPred::TempTest(matches!(i.op, Op::Truthy(_))));
                continue;
            }
            _ => return Err((i.src, blocked(&i.op))),
        };
        let Some(slot) = slot else { return Err((i.src, "the key is not a constant own slot in bounds")) };
        if let Some(x) = write {
            if !number(p, x) { return Err((i.src, "a store may require conversion or retain a reference")); }
        } else {
            reads += 1;
        }
        plan.uses.insert(i.dst, IPred::TempSlot(slot as u32));
    }
    if reads == 0 { return Err((root.src, "no direct slot read was found")); }
    Ok(plan)
}

/// Decisions on the original bodies only. A specialized clone keeps its own
/// predictions. The committed IPreds are part of the compilation unit key.
pub fn analyze(f: &Func, p: &FuncPred, bindings: &Builtins, report: bool) -> (BTreeMap<ValId, IPred>, Vec<Note>) {
    let mut updates = BTreeMap::new();
    let mut notes = Vec::new();
    if f.gk != GenKind::None || f.is_init || p.dead_fn || p.check || p.ctr_generic.is_some() ||
       !f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, Op::NewArr(_) | Op::NewObj(..) | Op::Construct(..))) {
        return (updates, notes);
    }
    let mut defs = vec![None; f.tys.len()];
    let mut candidates = Vec::new();
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        defs[i.dst as usize] = Some(i);
        if matches!(i.op, Op::NewArr(_) | Op::NewObj(..) | Op::Construct(..))
            && !matches!(p.insts.get(&i.dst), Some(IPred::SrNew | IPred::EmptyRo))
            && !p.stack.contains_key(&i.dst) && !p.ro_mark.contains(&i.dst) {
            candidates.push(i);
        }
    }
    if candidates.is_empty() { return (updates, notes); }
    let mut users: FxHashMap<ValId, Vec<&Inst>> = candidates.iter().map(|i| (i.dst, Vec::new())).collect();
    let mut escape = FxHashMap::default();
    let mut joins = FxHashMap::default();
    for b in &f.blocks {
        for i in &b.insts {
            predict::for_each_operand(&i.op, |v| {
                if let Some(us) = users.get_mut(&v) { us.push(i); }
            });
        }
        if let Term::Jump(t, args) = &b.term && let Some(i) = b.insts.last()
            && matches!(i.op, Op::NewObj(..)) && let Some(pos) = args.iter().position(|x| *x == i.dst) {
            joins.insert(i.dst, (*t, pos));
        }
        for (_, args) in mir::edges(b) {
            for a in args { escape.insert(*a, "a control-flow edge can carry the reference to another use"); }
        }
        match b.term {
            Term::Return(x) => { escape.insert(x, "the caller receives the reference"); }
            Term::Throw(x, ..) => { escape.insert(x, "an exception carries the reference"); }
            Term::Branch(x, ..) => { escape.insert(x, "the branch observes the value directly"); }
            _ => {}
        }
    }
    let mut depths = FxHashMap::default();
    if report {
        for (b, d) in f.blocks.iter().zip(predict::loop_depth(f)) {
            for i in &b.insts {
                depths.entry(i.src).and_modify(|x: &mut u32| *x = (*x).max(d)).or_insert(d);
            }
        }
    }
    let mut slots = 0;
    for i in candidates {
        let v = i.dst;
        if let Op::NewObj(keys, _) = &i.op
            && (1..=8).contains(&keys.len()) && let Some(&edge) = joins.get(&v)
            && let Some(result) = optional::propose(f, p, i, keys, &defs, slots, edge)
        {
            let reason = match result {
                Ok(reads) => {
                    updates.insert(v, IPred::TempPresent(keys.len() as u32));
                    for (dst, slot) in reads {
                        updates.insert(dst, IPred::TempRead(v, slot));
                    }
                    slots += keys.len();
                    None
                }
                Err(why) => Some(why),
            };
            if report {
                let depth = depths.get(&i.src).copied().unwrap_or_default();
                notes.push(Note {site: i.src, at: i.src, depth, kind: Kind::OptionalRecord, reason});
            }
            continue;
        }
        let (kind, len) = match &i.op {
            Op::NewArr(xs) if xs.iter().all(|&x| number(p, x)) => (Kind::Array, xs.len()),
            Op::NewObj(keys, xs) if keys.len() == xs.len() && xs.iter().all(|&x| number(p, x)) => (Kind::Record, xs.len()),
            Op::Construct(c, args, nt, _) if c == nt && args.len() == 1 => {
                let Some(Inst { op: Op::LoadModVar(d), .. }) = defs[*c as usize] else { continue };
                let Some(&kind) = bindings.get(d) else { continue };
                let Some(Inst { op: Op::Const(Const::Num(n)), .. }) = defs[args[0] as usize] else { continue };
                if n.fract() != 0.0 { continue; }
                (kind, *n as usize)
            }
            _ => continue,
        };
        if !(1..=8).contains(&len) { continue; }
        let result = if let Some(&reason) = escape.get(&v) {
            Err((i.src, reason))
        } else if slots + len > 32 {
            Err((i.src, "the per-function local slot budget is exhausted"))
        } else {
            propose(i, kind, len, &defs, &users[&v], p)
        };
        let (at, reason) = match result {
            Ok(plan) if check::accept(f, p, bindings, &plan) => {
                updates.insert(v, IPred::TempNew(kind, len as u32));
                updates.extend(plan.uses);
                slots += len;
                (i.src, None)
            }
            Ok(_) => (i.src, Some("the independent check could not certify every use")),
            Err((at, why)) => (at, Some(why)),
        };
        if report {
            let at = if at == u32::MAX { i.src } else { at };
            let depth = depths.get(&at).copied().unwrap_or_default();
            notes.push(Note { site: i.src, at, depth, kind, reason });
        }
    }
    (updates, notes)
}
