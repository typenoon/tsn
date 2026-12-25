//! C for exceptions, generators and async functions (decision §8.1).
//!
//! Exceptions: after an operation with an exception edge, `if (tsn2_pend)` → record the location (first check point
//! only, rt/tsn2_exc.h) and go to the handler block (with its arguments) or return from the function.
//!
//! Generators / async functions (the LIR state machine): the function's body becomes `r_<id>(frame, resumeKind,
//! resumeValue)`; each Yield / Await terminator is a state. Suspending saves the values live at the resume block into
//! the frame's slots and returns with `fr->why` = 1 (yield) / 2 (await); resuming dispatches on `fr->state`, restores
//! those values and jumps to the resume block. Captured variables are cells (already heap objects), parameters, `this`
//! and the environment live in the frame. `f_<id>` (the function's ordinary entry) creates the frame and hands it to the
//! runtime driver of its kind (rt/tsn2_async.h).
use super::*;
use crate::hir::GenKind;
use crate::lir::{LBlock, LExc, LInst};
use crate::lir_opt::OOp;

fn lname(f: &LFunc, off: u32) -> Option<String> {
    f.locs.iter().position(|l| l.off == off).map(|k| format!("TSN2_LOC({:016x}, {k})", f.id.0))
}

/// Error.stack (rt/tsn2_srcpos.h): the C-line marker of an instruction that has a source location (its return
/// addresses map to that location through the line table and the function's position table, emit_c_srcpos.rs), ""
/// otherwise.
pub fn pos(f: &LFunc, i: &LInst) -> String {
    match f.locs.iter().position(|l| l.off == i.src) {
        Some(k) => super::srcpos::marker(k),
        None => String::new(),
    }
}

// Locations are sorted by source offset across modules. The first can belong to
// an inlined callee. The symbol and the implicit URL in the position table must agree.
pub(super) fn function_url(f: &LFunc) -> &str {
    f.locs.iter().find(|l| l.inl.is_empty()).map(|l| l.url.as_str())
        .or_else(|| f.locs.iter().filter_map(|l| l.inl.last()).map(|fr| fr.url.as_str()).find(|u| !u.is_empty()))
        .unwrap_or("")
}

/// The function's entries in the program's function table (Error.stack frames: name, file, kind).
/// `fnsym` still writes `TSN2_FNSYM` / `TSN2_FNSYMI` into the C text (no-op macros, read by profiling/size scripts);
/// `fnsyms` returns the same entries for global deduplication into packed `tsn2_fns` + `tsn2_fnstr`.
pub fn fnsyms(f: &LFunc) -> Vec<super::FnSym> {
    use crate::hir::FnKind;
    let kind = match f.kind {
        FnKind::Init => 2,
        FnKind::ClassBase | FnKind::ClassDerived | FnKind::ClassDerivedDefault => 1,
        _ => 0,
    } | if f.hint.is_some() || f.rcon.is_some() { 8 } else { 0 };
    let name = if f.is_init { "" } else { f.name.as_str() };
    let url = function_url(f);
    let mut out = vec![super::FnSym { id: f.id.0, name: name.to_string(), url: url.to_string(), kind }];
    let mut seen: Vec<u64> = vec![f.id.0];
    for l in &f.locs {
        let n = l.inl.len();
        for fr in l.inl.iter().take(n.saturating_sub(1)) {
            if !seen.contains(&fr.id) {
                seen.push(fr.id);
                out.push(super::FnSym { id: fr.id, name: fr.name.clone(), url: fr.url.clone(), kind: fr.kind as u32 });
            }
        }
    }
    out
}

/// The function's entry in the program's function table (Error.stack frames: name, file, kind).
pub fn fnsym(o: &mut String, f: &LFunc) {
    let syms = fnsyms(f);
    if let Some(first) = syms.first() {
        let _ = writeln!(o, "TSN2_FNSYM({:016x}, {}, {}, {})", first.id, c_str(&first.name), c_str(&first.url), first.kind);
    }
    for s in syms.iter().skip(1) {
        let _ = writeln!(o, "TSN2_FNSYMI({:016x}, {}, {}, {})", s.id, c_str(&s.name), c_str(&s.url), s.kind);
    }
}

pub fn op_expr(f: &LFunc, fr: &emit_gc::Frame, strs: &Strings, i: &LInst) -> Option<String> {
    Some(match &i.op {
        LOp::CatchValue => "tsn2_catch()".into(),
        // where a constructed Error captures its stack: the outermost `new` (a super() call inherits it), restored after
        // the construct so a `new` inside a constructor does not leave its own site for the super() call that follows
        LOp::Construct(_, _, _, text) if strs.list.get(*text as usize).is_some_and(|t| t == "Super constructor") => expr(f, fr, strs, &i.op),
        LOp::Construct(..) => format!(
            "TSN2_NEW_SITE({}, {})",
            lname(f, i.src).unwrap_or("NULL".into()),
            expr(f, fr, strs, &i.op)
        ),
        LOp::ResumeKind => "(double)rk_".into(),
        LOp::ResumeVal => "rv_".into(),
        LOp::DelegateIter(v) => format!("tsn2_deleg_iter({}, {})", fr.v(*v), matches!(f.gk, GenKind::AsyncGen) as u8),
        LOp::DelegateStep(it, k, v) => format!("tsn2_deleg_step{}({}, {}, {})", if matches!(f.gk, GenKind::AsyncGen) { "" } else { "_s" }, fr.v(*it), fr.v(*k), fr.v(*v)),
        _ => return None,
    })
}

fn leave(o: &mut String, f: &LFunc, fr: &emit_gc::Frame, e: &LExc) {
    match e {
        LExc::None => {}
        LExc::Ret => o.push_str("return TSN2_UNDEF; "),
        LExc::To(h, args) => {
            let _ = write!(o, "{}goto b{h}; ", copies(f, fr, *h, args));
        }
    }
}

/// A type check (src/lir_typechk.rs): printed whole, with its own way out.
pub fn type_chk(o: &mut String, f: &LFunc, fr: &emit_gc::Frame, i: &LInst) -> bool {
    if !matches!(i.op, LOp::Opt(crate::lir_opt::OOp::TyChk(..))) {
        return false;
    }
    let loc = lname(f, i.src).unwrap_or("NULL".into());
    crate::lir_typechk::emit(o, i, fr.v(i.dst), &|v| fr.v(v).to_string(), &pos(f, i), &|o, e| leave(o, f, fr, e), &loc)
}

/// The pending-exception check after an instruction with an exception edge.
/// `sited(k)`: in a split program the operation itself records the place, location k (emit_c_site.rs).
pub fn check(o: &mut String, f: &LFunc, fr: &emit_gc::Frame, i: &LInst, sited: &dyn Fn(u32) -> bool) {
    if matches!(i.exc, LExc::None) || no_pend(i) {
        return;
    }
    let site = f.locs.iter().position(|l| l.off == i.src).is_some_and(|k| sited(k as u32));
    o.push_str("  if (__builtin_expect(tsn2_pend, 0)) { ");
    if let Some(l) = lname(f, i.src) {
        if matches!(i.exc, LExc::Ret) {
            let _ = writeln!(o, "{} }}", if site { format!("TSN2_SITE_RET({l})") } else { format!("TSN2_CHK_RET({l})") });
            return;
        }
        let _ = write!(o, "{} ", if site { format!("TSN2_SITE_AT({l})") } else { format!("TSN2_CHK_AT({l})") });
    }
    leave(o, f, fr, &i.exc);
    o.push_str("}\n");
}

/// MEASUREMENT ONLY (REPORT-v2opt, the cost of the pending-exception checks): `TSN_V2_NOPEND=all` emits no check at
/// all, `=noncall` none after an operation that is not a call / construct (the program is wrong if anything throws)
fn no_pend(i: &LInst) -> bool {
    static M: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    match *M.get_or_init(|| match std::env::var("TSN_V2_NOPEND").as_deref() {
        Ok("all") => 2,
        Ok("noncall") => 1,
        _ => 0,
    }) {
        2 => true,
        1 => !matches!(
            i.op,
            LOp::CallDirect(..) | LOp::EvalMods(..) | LOp::Call(..) | LOp::Construct(..) | LOp::Opt(OOp::SmallSetNew(..) | OOp::SmallSetAdd(..) | OOp::SmallSetHas(..)) | LOp::CallMethodIC(..) | LOp::CallMethodElem(..)
        ) && !matches!(&i.op, LOp::Opt(o) if format!("{o:?}").starts_with("Call")),
        _ => false,
    }
}

/// The function's one way out of the check points that know where they are (REPORT-v2pi §33): they set `xl_`.
fn shared_exit(f: &LFunc) -> bool {
    f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.exc, LExc::Ret) && f.locs.iter().any(|l| l.off == i.src))
}

pub fn exit_decl(o: &mut String, f: &LFunc) {
    if shared_exit(f) {
        o.push_str("  TSN2_EXIT_DECL\n");
    }
}

pub fn exit_label(o: &mut String, f: &LFunc) {
    if shared_exit(f) {
        o.push_str("TSN2_EXIT_LABEL\n");
    }
}

pub fn throw(o: &mut String, f: &LFunc, fr: &emit_gc::Frame, v: LVal, e: &LExc, off: u32) {
    if off == u32::MAX {
        let _ = write!(o, "  tsn2_rethrow({}); ", fr.v(v));
    } else {
        let _ = write!(o, "  tsn2_throw({}, {}); ", fr.v(v), lname(f, off).unwrap_or("NULL".into()));
    }
    leave(o, f, fr, e);
    o.push('\n');
}

/// LIR values an operation reads (emit_gc's list, without its entry pseudo-values).
pub(crate) fn operands(f: &LFunc, op: &LOp) -> Vec<LVal> {
    let mut out = Vec::new();
    emit_gc::uses(f, op, &mut out);
    out.into_iter().filter(|&v| v < f.tys.len()).map(|v| v as LVal).collect()
}

/// Every LIR value an operation, an edge or a terminator reads.
pub(crate) fn reads(f: &LFunc) -> Vec<LVal> {
    reads_where(f, |_| true)
}

/// Include all edge and terminator arguments, but only selected operations.
pub(super) fn reads_where(f: &LFunc, mut include: impl FnMut(&LInst) -> bool) -> Vec<LVal> {
    let mut out = Vec::new();
    for b in &f.blocks {
        out.extend(b.insts.iter().filter(|i| include(i)).flat_map(|i| operands(f, &i.op)));
        out.extend(succs(b).into_iter().flat_map(|(_, a)| a));
        match &b.term {
            LTerm::Branch(v, ..) | LTerm::Return(v) | LTerm::Yield(v, _) | LTerm::Await(v, _) | LTerm::Throw(v, ..) => out.push(*v),
            LTerm::Jump(..) | LTerm::Unreachable => {}
        }
    }
    out
}

/// Successor edges of a LIR block with their arguments (terminator and exception edges).
pub(crate) fn succs(b: &LBlock) -> Vec<(u32, Vec<LVal>)> {
    let mut out = match &b.term {
        LTerm::Jump(t, a) => vec![(*t, a.clone())],
        LTerm::Branch(_, t, ta, e, ea) => vec![(*t, ta.clone()), (*e, ea.clone())],
        LTerm::Throw(_, LExc::To(h, a), _) => vec![(*h, a.clone())],
        LTerm::Yield(_, r) | LTerm::Await(_, r) => vec![(*r, vec![])],
        _ => vec![],
    };
    for i in &b.insts {
        if let LExc::To(h, a) = &i.exc {
            out.push((*h, a.clone()));
        }
    }
    out
}

/// Values live at the entry of each block (backward dataflow to a fixpoint).
pub(crate) fn live_in(f: &LFunc) -> Vec<rustc_hash::FxHashSet<LVal>> {
    use rustc_hash::FxHashSet;
    let n = f.blocks.len();
    // per block: values used before being defined in it (edge arguments count as uses at the end), values defined
    let mut gen_: Vec<FxHashSet<LVal>> = vec![FxHashSet::default(); n];
    let mut kill: Vec<FxHashSet<LVal>> = vec![FxHashSet::default(); n];
    for (bi, b) in f.blocks.iter().enumerate() {
        let (g, k) = (&mut gen_[bi], &mut kill[bi]);
        for &p in &b.params {
            k.insert(p);
        }
        let use_ = |v: LVal, k: &FxHashSet<LVal>, g: &mut FxHashSet<LVal>| {
            if !k.contains(&v) {
                g.insert(v);
            }
        };
        for i in &b.insts {
            for v in operands(f, &i.op) {
                use_(v, k, g);
            }
            k.insert(i.dst);
        }
        match &b.term {
            LTerm::Branch(c, ..) => use_(*c, k, g),
            LTerm::Return(v) | LTerm::Throw(v, ..) | LTerm::Yield(v, _) | LTerm::Await(v, _) => use_(*v, k, g),
            _ => {}
        }
        for (_, args) in succs(b) {
            for a in args {
                use_(a, k, g);
            }
        }
    }
    let mut live: Vec<FxHashSet<LVal>> = gen_.clone();
    loop {
        let mut changed = false;
        for bi in (0..n).rev() {
            let mut out: FxHashSet<LVal> = FxHashSet::default();
            for (s, _) in succs(&f.blocks[bi]) {
                for &v in &live[s as usize] {
                    if !f.blocks[s as usize].params.contains(&v) {
                        out.insert(v);
                    }
                }
            }
            for v in out {
                if !kill[bi].contains(&v) && live[bi].insert(v) {
                    changed = true;
                }
            }
        }
        if !changed {
            return live;
        }
    }
}

pub struct Machine {
    /// per suspension: (resume block, state number, saved values: (value, first slot, the C-frame record I_[n] it is))
    states: Vec<(u32, u32, Vec<(LVal, usize, Option<u32>)>)>,
    nslots: usize,
}

/// the words of a TsnIter2 (rt/tsn2_syn.h) saved in the frame for a record in the C frame (lir_iter.rs IterHere)
const REC_SLOTS: usize = 5;

fn slot_field(t: LTy) -> &'static str {
    match t {
        LTy::F64 => "d",
        // integers of the prediction layer (lir_opt.rs): exact in a double
        LTy::I32 | LTy::I64 => "d",
        LTy::Bool => "b",
        LTy::V => "v",
        LTy::Cell => "c",
    }
}

impl Machine {
    pub fn new(f: &LFunc) -> Option<Machine> {
        if f.gk == GenKind::None {
            return None;
        }
        let live = live_in(f);
        // the values that are a C-frame record of a for-of / destructuring (its own value and the block parameters it flows into)
        let mut rec: rustc_hash::FxHashMap<LVal, u32> = rustc_hash::FxHashMap::default();
        for b in &f.blocks {
            for i in &b.insts {
                if let LOp::Opt(OOp::IterHere(n, "tsn2_get_iterator_at", _)) = &i.op {
                    rec.insert(i.dst, *n);
                }
            }
        }
        loop {
            let k = rec.len();
            for b in &f.blocks {
                for (t, args) in succs(b) {
                    for (j, a) in args.iter().enumerate() {
                        if let (Some(&n), Some(&p)) = (rec.get(a), f.blocks[t as usize].params.get(j)) {
                            rec.insert(p, n);
                        }
                    }
                }
            }
            if rec.len() == k {
                break;
            }
        }
        let mut states = Vec::new();
        let mut nslots = 0;
        for b in &f.blocks {
            if let LTerm::Yield(_, r) | LTerm::Await(_, r) = &b.term {
                let mut vs: Vec<LVal> = live[*r as usize].iter().copied().collect();
                vs.sort();
                let mut at = 0;
                let mut seen: Vec<(u32, usize)> = Vec::new();
                let mut lay = Vec::new();
                for v in vs {
                    match rec.get(&v) {
                        Some(&n) => match seen.iter().find(|s| s.0 == n) {
                            Some(&(_, sl)) => lay.push((v, sl, Some(n))),
                            None => {
                                seen.push((n, at));
                                lay.push((v, at, Some(n)));
                                at += REC_SLOTS;
                            }
                        },
                        None => {
                            lay.push((v, at, None));
                            at += 1;
                        }
                    }
                }
                nslots = nslots.max(at);
                states.push((*r, states.len() as u32 + 1, lay));
            }
        }
        Some(Machine { states, nslots })
    }

    /// per suspension (resume block, state number, saved values: (value, first slot, its C-frame record)); the frame's
    /// slots before the parameters (src/emit_forge.rs: the same frame layout)
    #[cfg_attr(not(feature = "forge"), allow(dead_code))]
    pub fn layout(&self) -> (&[(u32, u32, Vec<(LVal, usize, Option<u32>)>)], usize) {
        (&self.states, self.nslots)
    }

    fn state_of(&self, resume: u32) -> &(u32, u32, Vec<(LVal, usize, Option<u32>)>) {
        self.states.iter().find(|s| s.0 == resume).unwrap()
    }

    /// The resumable body: the frame's entry values as the usual names (`env`, `this_`, `a<i>`), then the GC frame
    /// (emit_gc.rs), then the dispatch on the resume point. The suspended state lives in the generator frame, a GC
    /// block (tsn2_gframe_new, rt/tsn2_async.h). GC invariant: the body writes the frame only in `suspend`, right before
    /// it returns (the driver's tsn2_gframe_run then dirties the frame's cards), so those stores need no barrier.
    pub fn head(&self, o: &mut String, f: &LFunc, fr: &emit_gc::Frame) {
        // A non-suspending async call has no resumable state. Give the synchronous
        // body the entry arguments directly, preserving the r_ name for backtraces.
        let instant = f.gk == GenKind::Async && self.states.is_empty();
        if instant {
            let _ = writeln!(o, "static TsnV r_{:016x}({}) {{ // {}", f.id.0, params(f), cmt(&f.name));
        } else {
            let _ = writeln!(o, "static TsnV r_{:016x}(TsnGFrame2 *gf_, int rk, TsnV rv) {{ // {}", f.id.0, cmt(&f.name));
            o.push_str("  TsnV *env = gf_->env; TsnV this_ = gf_->this_; TsnV nt_ = TSN2_UNDEF; double rk_ = rk; TsnV rv_ = rv; (void)env; (void)this_; (void)nt_; (void)rk_; (void)rv_;\n");
            for i in 0..f.nparams {
                let _ = writeln!(o, "  TsnV a{i} = gf_->s[{}].v; (void)a{i};", self.nslots + i as usize);
            }
        }
        o.push_str(&fr.prologue());
        for (v, t) in f.tys.iter().enumerate() {
            if fr.names[v].starts_with('v') {
                let _ = writeln!(o, "  {} v{v};", cty(*t));
            }
        }
        o.push_str(crate::esccount::enter());
        if instant {
            return;
        }
        o.push_str("  gf_->why = 0;\n  switch (gf_->state) {\n  case 0: goto b0;\n");
        for (r, k, vs) in &self.states {
            let _ = write!(o, "  case {k}: ");
            let mut done: Vec<u32> = Vec::new();
            for &(v, i, r) in vs {
                match r {
                    Some(n) => {
                        if !done.contains(&n) {
                            done.push(n);
                            let _ = write!(o, "{} = tsn2_iter_back(&I_[{n}], &gf_->s[{i}]); ", fr.v(v));
                        } else {
                            let _ = write!(o, "{} = tsn2_ov((TsnObj2 *)(void *)&I_[{n}]); ", fr.v(v));
                        }
                    }
                    None => {
                        let _ = write!(o, "{} = gf_->s[{i}].{}; ", fr.v(v), slot_field(f.tys[v as usize]));
                    }
                }
            }
            let _ = writeln!(o, "goto b{r};");
        }
        o.push_str("  default: __builtin_unreachable();\n  }\n");
    }

    pub fn suspend(&self, o: &mut String, f: &LFunc, fr: &emit_gc::Frame, v: LVal, resume: u32, is_await: bool) {
        let (_, k, vs) = self.state_of(resume);
        o.push_str("  ");
        let mut done: Vec<u32> = Vec::new();
        for &(x, i, r) in vs {
            if let Some(n) = r {
                // (the record's words: tsn2_iter_init writes every byte, so no word is half of an old value)
                if !done.contains(&n) {
                    done.push(n);
                    let _ = write!(o, "tsn2_iter_keep(&gf_->s[{i}], &I_[{n}]); ");
                }
                continue;
            }
            // (a bool as a whole word: the collector takes a slot's word for what was last stored there)
            let sf = slot_field(f.tys[x as usize]);
            let _ = write!(o, "gf_->s[{i}].{} = {}; ", if sf == "b" { "u" } else { sf }, fr.v(x));
        }
        let _ = writeln!(o, "gf_->state = {k}; gf_->why = {}; return {};", if is_await { 2 } else { 1 }, fr.v(v));
    }

    /// The function's ordinary entry: a new frame, handed to the driver of its kind.
    pub fn entry(&self, o: &mut String, f: &LFunc) {
        let _ = writeln!(o, "TSN2_UFN TsnV {}({}) {{", fname(f.id), params(f));
        if f.gk == GenKind::Async && self.states.is_empty() {
            // As in tsn2_async_start/step, allocate the promise before user code,
            // turn throws into rejections and resolve (including thenables) normally.
            let _ = write!(o, "  (void)nt_; TsnV p_ = tsn2_prom_new();\n  TsnV r_ = r_{:016x}(env, this_, TSN2_UNDEF", f.id.0);
            for i in 0..f.nparams {
                let _ = write!(o, ", a{i}");
            }
            o.push_str(");\n  return tsn2_async_finish(p_, r_);\n}\n");
            return;
        }
        let args = if f.nparams == 0 { "NULL".to_string() } else { format!("(TsnV[]){{{}}}", (0..f.nparams).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ")) };
        if f.gk == GenKind::Generator {
            // (the generator object and its frame are one block)
            let _ = writeln!(o, "  (void)nt_; return tsn2_gen_new(r_{:016x}, env, this_, {}, {args}, {});\n}}\n", f.id.0, f.nparams, self.nslots);
            return;
        }
        let _ = writeln!(o, "  (void)nt_; TsnGFrame2 *gf_ = tsn2_gframe_new(r_{:016x}, env, this_, {}, {args}, {});", f.id.0, f.nparams, self.nslots);
        let start = match f.gk {
            GenKind::Generator => "tsn2_gen_start",
            GenKind::Async => "tsn2_async_start",
            GenKind::AsyncGen => "tsn2_agen_start",
            GenKind::None => unreachable!(),
        };
        let _ = writeln!(o, "  return {start}(gf_);\n}}\n");
    }
}
