//! Partial escape analysis for small dense array and data-record literals.
//!
//! The SSA inputs stay where JS evaluates them. Until the first operation that
//! needs identity, direct own reads can use those values. After publication even
//! a seemingly harmless read must execute the original Get (including its throw
//! edge): the object may now have different properties, length or accessors.
//!
//! A block argument carries either undefined (virtual) or the unique real
//! object. The dataflow masks below only rule out impossible states, never
//! establish that an escaped object still contains its initial values.
use super::hir::GenKind;
use super::inline::{for_each_edge_args, inst, map_op, new_val};
use super::mir::{self, Block, BlockId, Const, Exc, Func, Inst, MTy, Op, Term, ValId};
use super::predict::{any_operand, is_index_key};
use rustc_hash::FxHashMap;

const VIRTUAL: u8 = 1;
const REAL: u8 = 2;
const MIXED: u8 = VIRTUAL | REAL;

fn candidate(i: &Inst) -> bool {
    if !matches!(i.exc, Exc::None) {
        return false;
    }
    match &i.op {
        Op::NewArr(xs) => (1..=8).contains(&xs.len()),
        Op::NewObj(ks, xs) => {
            (1..=8).contains(&ks.len())
                && ks.len() == xs.len()
                && ks
                    .iter()
                    .enumerate()
                    .all(|(j, k)| k != "__proto__" && !k.contains('\0') && !is_index_key(k) && !ks[..j].contains(k))
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum Read {
    Slot(ValId),
    Length(usize),
}

fn read(lit: &Inst, op: &Op, constants: &FxHashMap<ValId, Const>) -> Option<Read> {
    let key = match op {
        Op::GetProp(o, k) if *o == lit.dst => k,
        Op::GetElem(o, v) if *o == lit.dst => match constants.get(v)? {
            Const::Str(k) => k,
            Const::Num(x) if *x >= 0. && *x < 8. && x.fract() == 0. => {
                let Op::NewArr(xs) = &lit.op else { return None };
                return xs.get(*x as usize).copied().map(Read::Slot);
            }
            _ => return None,
        },
        _ => return None,
    };
    match &lit.op {
        Op::NewObj(ks, xs) => ks.iter().position(|k| k == key).map(|j| Read::Slot(xs[j])),
        Op::NewArr(xs) if key == "length" => Some(Read::Length(xs.len())),
        Op::NewArr(xs) if is_index_key(key) => xs.get(key.parse::<usize>().ok()?).copied().map(Read::Slot),
        _ => None,
    }
}

fn terminal(t: &Term, root: ValId) -> bool {
    matches!(t, Term::Return(v) | Term::Throw(v, _, _) if *v == root)
}

struct Plan {
    reads: FxHashMap<ValId, Read>,
    incoming: Vec<u8>,
    tail: Option<(usize, Vec<usize>)>,
}

fn plan(f: &Func, def: usize, lit: &Inst, constants: &FxHashMap<ValId, Const>) -> Option<Plan> {
    let root = lit.dst;
    let n = f.blocks.len();
    let mut preds = vec![vec![]; n];
    let mut succ = vec![vec![]; n];
    let mut live = vec![false; n];
    let mut forces = vec![false; n];
    let mut reads = FxHashMap::default();
    let mut early_read = vec![false; n];
    let mut work = vec![];
    for (b, block) in f.blocks.iter().enumerate() {
        if matches!(block.term, Term::Branch(c, ..) if c == root) {
            return None;
        }
        for (t, args) in mir::edges(block) {
            // An alias passed through a phi would need its own identity analysis.
            if args.contains(&root) {
                return None;
            }
            preds[t as usize].push(b);
            succ[b].push(t as usize);
        }
        let mut defined = b != def;
        for i in &block.insts {
            if i.dst == root {
                defined = true;
            }
            if !any_operand(&i.op, |v| v == root) {
                continue;
            }
            if !defined {
                return None;
            }
            live[b] = true;
            if let Some(r) = read(lit, &i.op, constants) {
                early_read[b] |= !forces[b];
                reads.insert(i.dst, r);
            } else {
                forces[b] = true;
            }
        }
        if terminal(&block.term, root) {
            live[b] = true;
            forces[b] = true;
        }
        if live[b] {
            work.push(b);
        }
    }
    // Leave wholly local objects and pure sinking to the existing passes.
    if reads.is_empty() || reads.len() > 8 || forces[def] || !forces.contains(&true) {
        return None;
    }

    // Stop at the allocation, including on loop backedges. Every visit starts
    // a new lifetime. Reject a region with an entry bypassing the definition.
    while let Some(b) = work.pop() {
        if b == def {
            continue;
        }
        if b == 0 || preds[b].is_empty() {
            return None;
        }
        for &p in &preds[b] {
            if !live[p] {
                live[p] = true;
                work.push(p);
            }
        }
    }
    let mut incoming = vec![0; n];
    incoming[def] = VIRTUAL;
    work.push(def);
    let mut bypass = false;
    while let Some(b) = work.pop() {
        let out = if forces[b] { REAL } else { incoming[b] };
        if out & VIRTUAL != 0 && (succ[b].is_empty() || succ[b].iter().any(|&t| t == def || !live[t])) {
            bypass = true;
        }
        for &t in &succ[b] {
            if t != def && live[t] && incoming[t] | out != incoming[t] {
                incoming[t] |= out;
                work.push(t);
            }
        }
    }
    if !bypass || live.iter().enumerate().any(|(b, &l)| l && incoming[b] == 0) {
        return None;
    }
    if !(0..n).any(|b| early_read[b] && incoming[b] & VIRTUAL != 0) {
        return None;
    }
    // A nonempty work list can have a syntactic bypass at its loop
    // condition even though the first iteration always calls pop() or
    // indexes it dynamically. Avoid paying a repeated guard just for length.
    if reads.values().all(|r| matches!(r, Read::Length(_))) {
        let edges: Vec<Vec<u32>> =
            succ.iter().map(|ts| ts.iter().filter(|&&t| t != def && live[t]).map(|&t| t as u32).collect()).collect();
        let cyclic = super::predict::on_cycle(&edges);
        if (0..n).any(|b| early_read[b] && incoming[b] == MIXED && cyclic[b]) {
            return None;
        }
    }
    // Bound code growth in branchy functions. Multiple publication sites
    // share the same token, even when control flow later loops back.
    let sites = (0..n).filter(|&b| forces[b] && incoming[b] & VIRTUAL != 0).count();
    if sites == 0 || sites > 4 {
        return None;
    }
    // A small return expression with several reads need not merge the
    // object and then test for undefined at every access. Keep the two
    // paths separate when every predecessor already knows which one to take.
    let outgoing = |p: usize| if forces[p] { REAL } else { incoming[p] };
    let tail = (0..n)
        .find(|&b| {
            let t = &f.blocks[b];
            incoming[b] == MIXED
                && !forces[b]
                && t.params.is_empty()
                && matches!(t.term, Term::Return(_))
                && t.insts.len() <= 12
                && t.insts.iter().filter(|i| reads.contains_key(&i.dst)).count() >= 2
                && t.insts.iter().all(|i| reads.contains_key(&i.dst) || matches!(i.op, Op::Const(_) | Op::Bin(..) | Op::Unary(..)))
                && preds[b].iter().all(|&p| matches!(outgoing(p), VIRTUAL | REAL))
        })
        .map(|b| (b, preds[b].iter().copied().filter(|&p| outgoing(p) == REAL).collect()));
    Some(Plan { reads, incoming, tail })
}

fn block(f: &mut Func, params: Vec<ValId>) -> BlockId {
    let id = f.blocks.len() as BlockId;
    f.blocks.push(Block { params, insts: vec![], term: Term::Unreachable });
    id
}

struct Cursor {
    b: BlockId,
    token: ValId,
    state: u8,
}

impl Cursor {
    fn emit(&self, f: &mut Func, i: Inst) {
        f.blocks[self.b as usize].insts.push(i);
    }

    fn branch(&self, f: &mut Func, yes: BlockId, ya: Vec<ValId>, no: BlockId, na: Vec<ValId>) {
        let empty = new_val(f, MTy::Bool);
        self.emit(f, inst(empty, Op::IsNullish(self.token), u32::MAX));
        f.blocks[self.b as usize].term = Term::Branch(empty, yes, ya, no, na);
    }

    fn materialize(&mut self, f: &mut Func, lit: &Inst) {
        if self.state == REAL {
            return;
        }
        let dst = new_val(f, MTy::V);
        let alloc = Inst { dst, ..lit.clone() };
        if self.state == MIXED {
            let make = block(f, vec![]);
            let joined = new_val(f, MTy::V);
            let cont = block(f, vec![joined]);
            self.branch(f, make, vec![], cont, vec![self.token]);
            f.blocks[make as usize].insts.push(alloc);
            f.blocks[make as usize].term = Term::Jump(cont, vec![dst]);
            self.b = cont;
            self.token = joined;
        } else {
            self.emit(f, alloc);
            self.token = dst;
        }
        self.state = REAL;
    }

    fn load(&mut self, f: &mut Func, lit: &Inst, mut i: Inst, r: Read) {
        let initial = match r {
            Read::Slot(v) => v,
            Read::Length(n) => {
                let v = new_val(f, MTy::F64);
                self.emit(f, inst(v, Op::Const(Const::Num(n as f64)), i.src));
                v
            }
        };
        // Original result becomes the continuation parameter. Reuse the
        // existing representation conversions for MIR edge arguments.
        let cont = block(f, vec![i.dst]);
        if self.state == MIXED {
            let real = block(f, vec![]);
            self.branch(f, cont, vec![initial], real, vec![]);
            i.op = map_op(&i.op, &|v| if v == lit.dst { self.token } else { v });
            i.dst = new_val(f, f.tys[i.dst as usize]);
            f.blocks[real as usize].term = Term::Jump(cont, vec![i.dst]);
            f.blocks[real as usize].insts.push(i);
        } else {
            f.blocks[self.b as usize].term = Term::Jump(cont, vec![initial]);
        }
        self.b = cont;
    }
}

// This terminal block has neither arguments nor successors. All locally
// defined values stay inside it. Only the real copy executes the original
// Get operations. The two paths evaluate the same expression in source order.
fn split_tail(f: &mut Func, b: usize, real_preds: &[usize]) {
    let mut copy = f.blocks[b].clone();
    let mut names = FxHashMap::default();
    for i in &mut copy.insts {
        i.op = map_op(&i.op, &|v| *names.get(&v).unwrap_or(&v));
        let dst = new_val(f, f.tys[i.dst as usize]);
        names.insert(i.dst, dst);
        i.dst = dst;
    }
    let Term::Return(v) = &mut copy.term else { unreachable!() };
    if let Some(&dest) = names.get(v) {
        *v = dest;
    }
    let target = f.blocks.len() as BlockId;
    f.blocks.push(copy);
    let redirect = |t: &mut BlockId| {
        if *t == b as BlockId {
            *t = target;
        }
    };
    for &p in real_preds {
        match &mut f.blocks[p].term {
            Term::Jump(t, _) => redirect(t),
            Term::Branch(_, t, _, e, _) => {
                redirect(t);
                redirect(e);
            }
            _ => unreachable!(),
        }
    }
}

fn rewrite(f: &mut Func, lit: &Inst, mut plan: Plan) {
    if let Some((b, real_preds)) = plan.tail.take() {
        split_tail(f, b, &real_preds);
        plan.incoming[b] = VIRTUAL;
        plan.incoming.push(REAL);
    }
    let root = lit.dst;
    let mut params = vec![None; plan.incoming.len()];
    for (b, &state) in plan.incoming.iter().enumerate() {
        if state & REAL != 0 {
            let v = new_val(f, MTy::V);
            f.blocks[b].params.push(v);
            params[b] = Some(v);
        }
    }
    for (b, &state) in plan.incoming.iter().enumerate() {
        if state == 0 {
            continue;
        }
        let mut cur = Cursor { b: b as u32, token: params[b].unwrap_or(root), state };
        let term = std::mem::replace(&mut f.blocks[b].term, Term::Unreachable);
        for mut i in std::mem::take(&mut f.blocks[b].insts) {
            if i.dst == root {
                i = inst(root, Op::Const(Const::Undef), u32::MAX);
            } else if any_operand(&i.op, |v| v == root) {
                if cur.state != REAL
                    && let Some(&r) = plan.reads.get(&i.dst)
                {
                    cur.load(f, lit, i, r);
                    continue;
                }
                cur.materialize(f, lit);
                i.op = map_op(&i.op, &|v| if v == root { cur.token } else { v });
            }
            cur.emit(f, i);
        }
        let term = if terminal(&term, root) {
            cur.materialize(f, lit);
            match term {
                Term::Return(_) => Term::Return(cur.token),
                Term::Throw(_, e, s) => Term::Throw(cur.token, e, s),
                _ => unreachable!(),
            }
        } else {
            term
        };
        let tail = &mut f.blocks[cur.b as usize];
        tail.term = term;
        for_each_edge_args(tail, &mut |t, args| {
            if params[t as usize].is_some() {
                args.push(cur.token);
            }
        });
    }
}

// Diagnostics only. Inlining can change the local source offset. Match the
// original source location and literal kind, then report once per inlined copy.
#[derive(Default)]
pub(super) struct Sources {
    sites: FxHashMap<String, rustc_hash::FxHashSet<(u32, u32, bool)>>,
}

impl Sources {
    pub fn record(&mut self, f: &Func, lit: &Inst) {
        if let Some(l) = f.locs.iter().find(|l| l.off == lit.src) {
            self.sites.entry(l.url.clone()).or_default().insert((l.line, l.col, matches!(lit.op, Op::NewArr(_))));
        }
    }

    pub fn annotate(&self, f: &Func, notes: &mut Vec<super::mir_temps::Note>) {
        use super::mir_temps::{Kind, Note};
        if self.sites.is_empty() {
            return;
        }
        let mut found = FxHashMap::default();
        for l in &f.locs {
            if let Some(sites) = self.sites.get(&l.url) {
                for array in [true, false] {
                    if sites.contains(&(l.line, l.col, array)) {
                        found.insert((l.off, array), false);
                    }
                }
            }
        }
        if found.is_empty() {
            return;
        }
        for (b, depth) in f.blocks.iter().zip(super::predict::loop_depth(f)) {
            for i in &b.insts {
                let array = match i.op {
                    Op::NewArr(_) => true,
                    Op::NewObj(..) => false,
                    _ => continue,
                };
                let Some(seen) = found.get_mut(&(i.src, array)) else { continue };
                if std::mem::replace(seen, true) {
                    continue;
                }
                let old = if array { Kind::Array } else { Kind::Record };
                notes.retain(|n| n.site != i.src || n.kind != old);
                let kind = if array { Kind::PartialArray } else { Kind::PartialRecord };
                notes.push(Note { site: i.src, at: i.src, depth, kind, reason: None });
            }
        }
    }
}

pub(super) fn run(f: &mut Func, dump: bool, mut report: impl FnMut(&Func, &Inst)) -> (usize, usize) {
    if f.is_init || f.gk != GenKind::None || !(2..=96).contains(&f.blocks.len()) || f.tys.len() > 512 {
        return (0, 0);
    }
    let mut candidates = vec![];
    for (index, b) in f.blocks.iter().enumerate() {
        if matches!(b.term, Term::Throw(_, Exc::To(..), _) | Term::Yield { .. } | Term::Await { .. }) {
            return (0, 0);
        }
        for i in &b.insts {
            if matches!(i.exc, Exc::To(..)) {
                return (0, 0);
            }
            if candidate(i) {
                candidates.push((index, i.dst));
            }
        }
    }
    if candidates.is_empty() {
        return (0, 0);
    }
    // After return/break MIR can retain unreachable blocks. LIR visits
    // those in index order, not dominance order, so splitting one could
    // place a definition *after* its use. Reachability of existing
    // instructions is invariant under the splits of other candidates.
    let reachable = super::inline::reachable_blocks(f);
    let constants = f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| match &i.op {
            Op::Const(c @ (Const::Num(_) | Const::Str(_))) => Some((i.dst, c.clone())),
            _ => None,
        })
        .collect();
    let (mut arrays, mut records) = (0, 0);
    for (_, root) in candidates.into_iter().filter(|(b, _)| reachable[*b]).take(16) {
        // Recompute after each rewrite. Nested literals may now force one
        // another at different points, and the block numbers may have changed.
        let Some((def, lit)) =
            f.blocks.iter().enumerate().find_map(|(b, block)| block.insts.iter().find(|i| i.dst == root).map(|i| (b, i)))
        else {
            continue;
        };
        let Some(p) = plan(f, def, lit, &constants) else { continue };
        let array = matches!(lit.op, Op::NewArr(_));
        if dump {
            eprintln!("v2 pea: {} v{root} {}", f.name, if array { "array" } else { "record" });
        }
        report(f, lit);
        let lit = lit.clone();
        rewrite(f, &lit, p);
        if array {
            arrays += 1;
        } else {
            records += 1;
        }
        if arrays + records == 4 {
            break;
        }
    }
    (arrays, records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeclId, FnKind};

    fn diamond() -> Func {
        let i = |v, op| inst(v, op, v);
        let b = |insts, term| Block { params: vec![], insts, term };
        Func {
            id: DeclId(42),
            name: "test".into(),
            nparams: 1,
            blocks: vec![
                b(
                    vec![i(0, Op::Param(0)), i(1, Op::NewObj(vec!["x".into()], vec![0])), i(2, Op::Truthy(0))],
                    Term::Branch(2, 1, vec![], 2, vec![]),
                ),
                b(vec![i(3, Op::StoreModVar(DeclId(43), 1))], Term::Jump(2, vec![])),
                b(vec![Inst { exc: Exc::Ret, ..i(4, Op::GetProp(1, "x".into())) }], Term::Return(4)),
            ],
            tys: vec![MTy::V, MTy::V, MTy::Bool, MTy::V, MTy::V],
            is_init: false,
            kind: FnKind::Normal,
            rest: false,
            inst_hint: 0,
            length: 1,
            ncaptures: 0,
            gk: GenKind::None,
            locs: vec![],
        }
    }

    #[test]
    fn bypass_and_published_reads_join() {
        let mut f = diamond();
        assert_eq!(run(&mut f, false, |_, _| {}), (0, 1));
        for b in &f.blocks {
            for (t, args) in mir::edges(b) {
                assert_eq!(args.len(), f.blocks[t as usize].params.len());
            }
        }
        assert!(matches!(f.blocks[0].insts[1].op, Op::Const(Const::Undef)));
        let obj = f.blocks[1].insts[0].dst;
        assert!(matches!(f.blocks[1].insts[0].op, Op::NewObj(..)));
        assert!(matches!(f.blocks[1].insts[1].op, Op::StoreModVar(_, x) if x == obj));
        assert!(matches!(&f.blocks[1].term, Term::Jump(2, args) if args == &[obj]));
        let p = f.blocks[2].params[0];
        let Term::Branch(_, join, args, real, _) = &f.blocks[2].term else { panic!() };
        assert_eq!(args, &[0]);
        assert_eq!(f.blocks[*join as usize].params, &[4]);
        let get = &f.blocks[*real as usize].insts[0];
        assert!(matches!(get.op, Op::GetProp(o, _) if o == p));
        assert!(matches!(get.exc, Exc::Ret));
        assert_eq!(get.src, 4);
    }

    #[test]
    fn short_return_keeps_real_and_virtual_inputs_separate() {
        let mut f = diamond();
        f.blocks[2].insts.push(inst(5, Op::GetProp(1, "x".into()), 5));
        f.blocks[2].insts.push(inst(6, Op::Bin(crate::hir::BinOp::Add, 4, 5), 6));
        f.blocks[2].term = Term::Return(6);
        f.tys.extend([MTy::V, MTy::V]);
        assert_eq!(run(&mut f, false, |_, _| {}), (0, 1));
        assert!(!f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, Op::IsNullish(_))));
        let Term::Jump(real, _) = f.blocks[1].term else { panic!() };
        let b = &f.blocks[real as usize];
        assert_eq!(b.insts.len(), 3);
        assert!(matches!(b.insts[2].op, Op::Bin(_, x, y) if x == b.insts[0].dst && y == b.insts[1].dst));
        assert!(matches!(b.term, Term::Return(v) if v == b.insts[2].dst && v != 6));
    }

    #[test]
    fn avoid_loop_carried_length_only_checks() {
        let mut f = diamond();
        f.blocks[0].insts[1].op = Op::NewArr(vec![0]);
        f.blocks[2].insts[0].op = Op::GetProp(1, "length".into());
        let mut simple = f.clone();
        assert_eq!(run(&mut simple, false, |_, _| {}), (1, 0));
        f.blocks[0].term = Term::Jump(2, vec![]);
        f.blocks[2].term = Term::Branch(2, 1, vec![], 3, vec![]);
        f.blocks.push(Block { params: vec![], insts: vec![], term: Term::Return(4) });
        assert_eq!(run(&mut f, false, |_, _| {}), (0, 0));
    }

    #[test]
    fn leave_unreachable_blocks_in_order() {
        let mut f = diamond();
        f.blocks[0].term = Term::Branch(2, 2, vec![], 3, vec![]);
        f.blocks[1].term = Term::Jump(3, vec![]);
        f.blocks.insert(0, Block { params: vec![], insts: vec![inst(5, Op::Const(Const::Undef), 5)], term: Term::Return(5) });
        f.tys.push(MTy::V);
        assert_eq!(run(&mut f, false, |_, _| {}), (0, 0));
        assert_eq!(f.blocks.len(), 4);
    }

    #[test]
    fn reject_unsupported_paths() {
        for j in 0..6 {
            let mut f = diamond();
            match j {
                0 => f.blocks[0].insts[1].op = Op::NewObj(vec!["x".into(), "x".into()], vec![0, 0]),
                1 => f.blocks[0].insts[1].op = Op::NewObj(vec!["__proto__".into()], vec![0]),
                2 => f.blocks[2].insts[0].op = Op::GetProp(1, "z".into()),
                3 => f.blocks[1].insts[0].exc = Exc::To(2, vec![]),
                4 => f.blocks[1].term = Term::Jump(2, vec![1]),
                _ => f.gk = GenKind::Async,
            }
            assert_eq!(run(&mut f, false, |_, _| {}), (0, 0));
        }
    }
}
