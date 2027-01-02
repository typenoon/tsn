//! The record of `for (x of v)`, `for (k in v)` and `[a, b] = v` (rt/tsn2_syn.h TsnIter2) in the C frame instead of the heap: only the
//! function that made it ever reads it. In generators and async functions, whose variables outlive a C frame, only a
//! record that no suspension keeps (it and the block parameters it flows into are not live at any resume point): a
//! destructuring, a loop without yield / await in its body.
//! `for (x of m.keys())` (values / entries, no arguments) whose call result only that record reads: the call is folded into
//! the record's making (OOp::IterHereKV), which puts a built-in Map / Set Iterator into the frame too (REPORT-v2stack step 3).
use super::hir::GenKind;
use super::lir::{LFunc, LOp, LVal, Strings};
use super::lir_opt::OOp;

/// places a frame has for them; the loops after that use the heap (stack space of recursive functions)
pub const MAX: u32 = 6;

pub fn run(f: &mut LFunc, strs: &Strings) {
    spread_objs(f);
    kv_pairs(f);
    segment_fields(f, strs);
    // (resumable bodies) the values a suspension keeps in the frame, and the records reaching them
    let kept: Option<rustc_hash::FxHashSet<super::lir::LVal>> = (f.gk != GenKind::None).then(|| {
        let live = super::emit_c::live_in(f);
        let mut kept = rustc_hash::FxHashSet::default();
        for b in &f.blocks {
            if let super::lir::LTerm::Yield(_, r) | super::lir::LTerm::Await(_, r) = &b.term {
                kept.extend(live[*r as usize].iter().copied());
            }
        }
        // a block parameter that is kept marks the values flowing into it (to a fixpoint)
        loop {
            let n = kept.len();
            for b in &f.blocks {
                for (t, args) in super::emit_c::succs(b) {
                    for (k, a) in args.iter().enumerate() {
                        if f.blocks[t as usize].params.get(k).is_some_and(|p| kept.contains(p)) {
                            kept.insert(*a);
                        }
                    }
                }
            }
            if kept.len() == n {
                break;
            }
        }
        kept
    });
    let mut uses = vec![0u32; f.tys.len()];
    for v in super::emit_c::reads(f) {
        if let Some(u) = uses.get_mut(v as usize) {
            *u += 1;
        }
    }
    let mut n = 0;
    for b in &mut f.blocks {
        let mut fold: Vec<usize> = Vec::new();
        for j in 0..b.insts.len() {
            let LOp::Rt(name @ ("tsn2_get_iterator" | "tsn2_get_iterator_pr" | "tsn2_forin_keys"), a) = &b.insts[j].op else { continue };
            // (a record a suspension keeps: saved into the generator frame and restored, emit_c_exc.rs; not a for-in key list
            // nor a Map / Set Iterator in KV_, whose words point into the C frame)
            let is_kept = kept.as_ref().is_some_and(|k| k.contains(&b.insts[j].dst));
            // (only in generators: an await costs a promise reaction and a microtask turn, beside which a heap record is small,
            // and the saving / restoring code at every await would grow async-heavy programs: pi's .text +15 KB)
            if n >= MAX || (is_kept && (*name == "tsn2_forin_keys" || f.gk != GenKind::Generator)) {
                continue;
            }
            let (name, v) = (*name, a[0]);
            // the call right before it, of a key-less iterator method, whose result nothing else reads
            let kv = (!is_kept && name == "tsn2_get_iterator" && j > 0 && b.insts[j - 1].dst == v && uses[v as usize] == 1 && format!("{:?}", b.insts[j - 1].exc) == format!("{:?}", b.insts[j].exc))
                .then(|| match &b.insts[j - 1].op {
                    LOp::CallMethodIC(_, o, k, args) | LOp::Opt(OOp::CallM(_, o, k, args)) if args.is_empty() => {
                        ["keys", "values", "entries"].into_iter().find(|m| strs.list[*k as usize] == *m).map(|m| (*o, m))
                    }
                    _ => None,
                })
                .flatten();
            b.insts[j].op = LOp::Opt(match kv {
                Some((o, m)) => {
                    fold.push(j - 1);
                    OOp::IterHereKV(n, o, m)
                }
                None => OOp::IterHere(
                    n,
                    match name {
                        "tsn2_get_iterator" => "tsn2_get_iterator_at",
                        "tsn2_get_iterator_pr" => "tsn2_get_iterator_pr_at",
                        _ => "tsn2_forin_keys_at",
                    },
                    v,
                ),
            });
            n += 1;
        }
        for &j in fold.iter().rev() {
            b.insts.remove(j);
        }
    }
}

/// `{ ...src, ... }` / `const { a, ...rest } = src`: fold `t = NewObj([], [])` + `CopyDataProperties(t, src, excl)` in the
/// same block (when nothing reads `t` before the copy) into `t = tsn2_spread_obj(src, excl)` (or `tsn2_spread_obj0(src)`
/// when `excl` is a single-use empty `NewArr([])`), pre-sizing `t` to `src`'s key count + slack so post-spread fields stay
/// inline without overflow allocation. `TSN_V2_SPREAD_OBJ=0` turns it off.
fn spread_objs(f: &mut LFunc) {
    if super::acccount::origin_on() || std::env::var("TSN_V2_SPREAD_OBJ").as_deref() == Ok("0") {
        return;
    }
    let mut uses = vec![0u32; f.tys.len()];
    for v in super::emit_c::reads(f) {
        if let Some(u) = uses.get_mut(v as usize) {
            *u += 1;
        }
    }
    for bi in 0..f.blocks.len() {
        let mut drop_ix: Vec<usize> = Vec::new();
        let mut rewrites: Vec<(usize, LVal, &'static str, Vec<LVal>)> = Vec::new();
        {
            let b = &f.blocks[bi];
            for j in 0..b.insts.len() {
                let LOp::Rt("tsn2_copy_data_props", args) = &b.insts[j].op else { continue };
                let &[t, src, excl] = args.as_slice() else { continue };
                if src == t || excl == t || uses.get(b.insts[j].dst as usize).copied().unwrap_or(0) != 0 {
                    continue;
                }
                if matches!(&b.insts[j].exc, super::lir::LExc::To(_, a) if a.contains(&t)) {
                    continue;
                }
                let Some(jt) = (0..j).rev().find(|&k| b.insts[k].dst == t) else { continue };
                if drop_ix.contains(&jt)
                    || !matches!(&b.insts[jt].op, LOp::NewObj(_, ks, vs) if ks.is_empty() && vs.is_empty())
                    || !matches!(b.insts[jt].exc, super::lir::LExc::None)
                {
                    continue;
                }
                let read_between = (jt + 1..j).any(|k| {
                    super::emit_c::operands(f, &b.insts[k].op).contains(&t)
                        || matches!(&b.insts[k].exc, super::lir::LExc::To(_, a) if a.contains(&t))
                });
                if read_between {
                    continue;
                }
                let empty_excl = (jt + 1..j).rev().find(|&k| b.insts[k].dst == excl).filter(|&ka| {
                    !drop_ix.contains(&ka)
                        && uses.get(excl as usize) == Some(&1)
                        && matches!(&b.insts[ka].op, LOp::NewArr(xs) if xs.is_empty())
                        && matches!(b.insts[ka].exc, super::lir::LExc::None)
                });
                drop_ix.push(jt);
                if let Some(ka) = empty_excl {
                    drop_ix.push(ka);
                    rewrites.push((j, t, "tsn2_spread_obj0", vec![src]));
                } else {
                    rewrites.push((j, t, "tsn2_spread_obj", vec![src, excl]));
                }
            }
        }
        let b = &mut f.blocks[bi];
        for (j, t, rt_fn, args) in rewrites {
            b.insts[j].dst = t;
            b.insts[j].op = LOp::Rt(rt_fn, args);
        }
        if !drop_ix.is_empty() {
            drop_ix.sort_unstable();
            for &k in drop_ix.iter().rev() {
                b.insts.remove(k);
            }
        }
    }
}

/// `for (const [k, v] of m)` without the pair: a record `it` whose every step value is only destructured (IteratorValue
/// read once, by a GetIterator whose record only gives elements and is closed) steps with tsn2_iter_step_pr, and the
/// destructuring reads the key and value it left in the record (rt/tsn2_iter_lib.h). At run time only a built-in Map /
/// Set Iterator of entries takes that path; any other iterator (an array of pairs, a generator, a patched one) steps and
/// is destructured as before, in the same calls. TSN_V2_KVPAIR=0 turns it off.
fn kv_pairs(f: &mut LFunc) {
    if std::env::var("TSN_V2_KVPAIR").as_deref() == Ok("0") {
        return;
    }
    let rt = |op: &LOp| -> Option<(&'static str, LVal)> {
        match op {
            LOp::Rt(n, a) if a.len() == 1 => Some((*n, a[0])),
            _ => None,
        }
    };
    let mut uses = vec![0u32; f.tys.len()];
    for v in super::emit_c::reads(f) {
        if let Some(u) = uses.get_mut(v as usize) {
            *u += 1;
        }
    }
    // per value: the runtime calls reading it as their one argument, by name
    let mut by: rustc_hash::FxHashMap<LVal, Vec<&'static str>> = rustc_hash::FxHashMap::default();
    let mut def: rustc_hash::FxHashMap<LVal, (&'static str, LVal)> = rustc_hash::FxHashMap::default();
    for b in &f.blocks {
        for i in &b.insts {
            if let Some((n, a)) = rt(&i.op) {
                by.entry(a).or_default().push(n);
                def.insert(i.dst, (n, a));
            }
        }
    }
    let only = |v: LVal, ok: &[&str]| by.get(&v).is_some_and(|ns| ns.len() as u32 == uses[v as usize] && ns.iter().all(|n| ok.contains(n)));
    // the destructured step values: v = IterValue(it), d = GetIterator(v), d only read by elements and closes
    let mut pairs: rustc_hash::FxHashMap<LVal, Vec<(LVal, LVal)>> = rustc_hash::FxHashMap::default(); // it -> (v, d)
    for b in &f.blocks {
        for i in &b.insts {
            let Some(("tsn2_get_iterator", v)) = rt(&i.op) else { continue };
            let Some(&("tsn2_iter_value", it)) = def.get(&v) else { continue };
            if uses[v as usize] == 1 && only(i.dst, &["tsn2_iter_next_or_undef", "tsn2_iter_skip", "tsn2_iter_close", "tsn2_iter_close_quiet"]) {
                pairs.entry(it).or_default().push((v, i.dst));
            }
        }
    }
    let mut ren: rustc_hash::FxHashMap<LVal, ()> = rustc_hash::FxHashMap::default();
    let mut its: rustc_hash::FxHashSet<LVal> = rustc_hash::FxHashSet::default();
    for (it, ps) in &pairs {
        // every value of `it` is such a pair, and `it` is only stepped, read and closed
        let nvals = by.get(it).map_or(0, |ns| ns.iter().filter(|n| **n == "tsn2_iter_value").count());
        if nvals != ps.len() || !only(*it, &["tsn2_iter_step", "tsn2_iter_value", "tsn2_iter_close", "tsn2_iter_close_quiet"]) {
            continue;
        }
        its.insert(*it);
        for &(v, d) in ps {
            ren.insert(v, ());
            ren.insert(d, ());
        }
    }
    if its.is_empty() {
        return;
    }
    for b in &mut f.blocks {
        for i in &mut b.insts {
            let dst = i.dst;
            let LOp::Rt(n, a) = &mut i.op else { continue };
            if a.len() != 1 {
                continue;
            }
            let x = a[0];
            *n = match *n {
                "tsn2_iter_step" if its.contains(&x) => "tsn2_iter_step_pr",
                "tsn2_iter_value" if its.contains(&x) => "tsn2_iter_value_pr",
                "tsn2_get_iterator" if ren.contains_key(&x) && ren.contains_key(&dst) => "tsn2_get_iterator_pr",
                "tsn2_iter_next_or_undef" if ren.contains_key(&x) => "tsn2_iter_next_pr",
                "tsn2_iter_skip" if ren.contains_key(&x) => "tsn2_iter_skip_pr",
                "tsn2_iter_close" if ren.contains_key(&x) => "tsn2_iter_close_pr",
                "tsn2_iter_close_quiet" if ren.contains_key(&x) => "tsn2_iter_close_quiet_pr",
                other => other,
            };
        }
    }
}

/// A fresh iterator record whose sole IterValue is read as .segment (possibly via
/// destructuring). Count every use, including exceptions and block arguments.
/// Retain the coercion and the property read in place. The runtime projects only
/// for the original SegmentIterator.next and otherwise runs the regular protocol.
fn segment_fields(f: &mut LFunc, strs: &Strings) {
    if !strs.list.iter().any(|k| k == "segment") {
        return;
    }
    let mut uses = vec![0usize; f.tys.len()];
    let mut allowed = vec![0usize; f.tys.len()];
    let mut source = vec![None; f.tys.len()];
    let mut steps = vec![0usize; f.tys.len()];
    let mut values = vec![0usize; f.tys.len()];
    let mut fresh = vec![false; f.tys.len()];
    for v in super::emit_c::reads(f) {
        uses[v as usize] += 1;
    }
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        let LOp::Rt(name, xs) = &i.op else { continue };
        let &[arg] = xs.as_slice() else { continue };
        let v = arg as usize;
        match *name {
            "tsn2_get_iterator" => fresh[i.dst as usize] = true,
            "tsn2_iter_step" => { steps[v] += 1; allowed[v] += 1; }
            "tsn2_iter_value" => { values[v] += 1; allowed[v] += 1; source[i.dst as usize] = Some((arg, false)); }
            "tsn2_iter_close" | "tsn2_iter_close_quiet" => allowed[v] += 1,
            "tsn2_require_obj_coercible" => source[i.dst as usize] = Some((arg, true)),
            _ => {}
        }
    }
    let mut projected = vec![false; f.tys.len()];
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        let (LOp::GetIC(_, obj, key) | LOp::Opt(OOp::GetM(_, obj, key))) = i.op else { continue };
        if strs.list[key as usize] != "segment" || uses[obj as usize] != 1 {
            continue;
        }
        let Some((mut it, coercion)) = source[obj as usize] else { continue };
        if coercion {
            if uses[it as usize] != 1 { continue; }
            let Some((record, false)) = source[it as usize] else { continue };
            it = record;
        }
        let n = it as usize;
        if fresh[n] && steps[n] == 1 && values[n] == 1 && uses[n] == allowed[n] {
            projected[n] = true;
            i.op = LOp::Rt("tsn2_iter_seg_field", vec![it, obj]);
        }
    }
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.insts) {
        if let LOp::Rt(name @ "tsn2_iter_step", args) = &mut i.op && projected[args[0] as usize] {
            *name = "tsn2_iter_step_seg";
        }
    }
}

/// A dense literal and the iterator that holds its only reference must
/// both live in this frame. Run after the iterator allocation budget and
/// pair folding, so a heap iterator can never retain a stack reference.
/// The caller has ruled out iterator patches and other stack literals.
pub fn local_arrays(f: &mut LFunc) {
    if f.gk != GenKind::None || !f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, LOp::NewArr(_))) {
        return;
    }
    // Count *all* uses (including handler arguments) against the permitted
    // unary operations. No copy of an earlier iterator may survive a loop.
    let mut total = vec![0usize; f.tys.len()];
    let mut allowed = vec![0usize; f.tys.len()];
    for v in super::emit_c::reads(f) {
        total[v as usize] += 1;
    }
    for i in f.blocks.iter().flat_map(|b| &b.insts) {
        if let LOp::Rt("tsn2_iter_step" | "tsn2_iter_value" | "tsn2_iter_close" | "tsn2_iter_close_quiet" |
            "tsn2_iter_next_or_undef" | "tsn2_iter_skip", args) = &i.op && let [it] = args.as_slice() {
            allowed[*it as usize] += 1;
        }
    }
    let mut n = 0;
    for b in &mut f.blocks {
        for j in 1..b.insts.len() {
            let it = b.insts[j].dst as usize;
            let LOp::Opt(OOp::IterHere(record, "tsn2_get_iterator_at", a)) = b.insts[j].op else { continue };
            let prev = &mut b.insts[j - 1];
            let LOp::NewArr(xs) = &prev.op else { continue };
            if prev.dst != a || !(1..=8).contains(&xs.len()) || total[a as usize] != 1
                || total[it] == 0 || total[it] != allowed[it] || !matches!(prev.exc, super::lir::LExc::None) {
                continue;
            }
            prev.op = LOp::Opt(OOp::NewArrStk(xs.clone(), a, super::mir_escape::arr_cap(xs.len())));
            b.insts[j].op = LOp::Opt(OOp::IterHere(record, "tsn2_get_iterator_lit_at", a));
            n += 1;
            if n == 2 { return; }
        }
    }
}
