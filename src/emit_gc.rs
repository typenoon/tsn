//! GC support of the C emission (docs/REPORT-v2gc.md): names of values, argument areas and the write-barrier choice.
//!
//! Roots are found conservatively on the machine stack (rt/tsn2_gc.h): every LIR value, parameter, `this`, new.target
//! and captured cell is a plain C local, which gcc may keep in a register or a stack slot as it likes (the collector spills
//! the registers and scans the stack; nothing on the stack is moved). The value arrays handed to the runtime and to callees
//! (argv, literal values) and the cell arrays handed to `tsn2_closure_c` are local arrays (`A_`, `C_`): on the stack while
//! the callee runs. What remains of the GC contract in compiled code is the card barrier: a store of a value that may be a
//! heap pointer into an existing block uses the `_wb` runtime variant.
use super::lir::{LFunc, LOp, LTy, LVal};

pub struct Frame {
    /// C expression of each LIR value (the local `v{n}`)
    pub names: Vec<String>,
    nparams: u32,
    ncaptures: u32,
    /// sizes of the argument area A_[] and the cell-argument area C_[]
    nargs: usize,
    ncells: usize,
    /// iteration records I_[] (OOp::IterHere)
    niters: usize,
    /// local Set state S_[][2] (lir_set.rs)
    nsets: usize,
    /// their Map / Set Iterator buffers KV_[] (OOp::IterHereKV)
    kv: bool,
    /// C expression of each scalar-replacement local (`l{n}`)
    locals_e: Vec<String>,
    /// values that may be heap pointers (barrier needed when stored into the heap)
    may_ptr: Vec<bool>,
    /// tagged values that are boxed doubles
    pub boxed: Vec<bool>,
    /// of such a value, the double it boxes (u32::MAX: not a BoxF64): emit_c.rs `mixed`
    pub box_src: Vec<u32>,
    /// tagged values read from a module variable (LOp::LoadMod): an element read keyed by one has a site cache (emit_c.rs);
    /// not in a module body, which runs once (a function no loop reaches, `once`, may still be hot: yaml's isScalar)
    pub modkey: Vec<bool>,
}

/// Whether the value defined by `op` can be a heap pointer (typeof results and string constants are interned, not in the heap).
fn op_may_ptr(op: &LOp) -> bool {
    !matches!(op, LOp::BoxF64(_) | LOp::BoxBool(_) | LOp::ConstUndef | LOp::ConstNull | LOp::ConstStr(_) | LOp::VTypeof(_))
}

/// The values an operation reads. Entry values are pseudo-values after the LIR values: `this` = n, new.target = n + 1,
/// parameter i = n + 2 + i, captured cell i = n + 2 + nparams + i.
pub(super) fn uses(f: &LFunc, op: &LOp, out: &mut Vec<usize>) {
    let n = f.tys.len();
    let mut u = |v: &LVal| out.push(*v as usize);
    match op {
        LOp::ConstF64(_) | LOp::ConstBool(_) | LOp::ConstUndef | LOp::ConstNull | LOp::ConstStr(_) | LOp::LoadMod(_) | LOp::FuncObj(_) | LOp::GlobalIC(..) | LOp::RegExpLit(..) => {}
        LOp::CatchValue | LOp::ResumeKind | LOp::ResumeVal => {}
        LOp::DelegateIter(a) => u(a),
        LOp::DelegateStep(a, b, c) => {
            u(a);
            u(b);
            u(c);
        }
        LOp::Param(i) => out.push(n + 2 + *i as usize),
        LOp::This => out.push(n),
        LOp::NewTarget => out.push(n + 1),
        LOp::EnvCell(i) | LOp::EnvVal(i) => out.push(n + 2 + f.nparams as usize + *i as usize),
        LOp::BoxF64(a)
        | LOp::BoxBool(a)
        | LOp::ToNumV(a)
        | LOp::ToNumMixV(a)
        | LOp::BoolToF64(a)
        | LOp::TruthyV(a)
        | LOp::TruthyF64(a)
        | LOp::F64Neg(a)
        | LOp::F64BitNot(a)
        | LOp::BoolNot(a)
        | LOp::VToStr(a)
        | LOp::VTypeof(a)
        | LOp::VIsNullish(a)
        | LOp::StoreMod(_, a)
        | LOp::NewCell(a)
        | LOp::LoadCell(a)
        | LOp::GetIC(_, a, _) => u(a),
        LOp::F64Bin(_, a, b)
        | LOp::F64Cmp(_, a, b)
        | LOp::BoolEq(_, a, b)
        | LOp::VAdd(a, b)
        | LOp::VCmp(_, a, b)
        | LOp::VRel(_, a, b)
        | LOp::GetElemV(a, b)
        | LOp::StoreCell(a, b)
        | LOp::SetIC(_, a, _, b) => {
            u(a);
            u(b);
        }
        LOp::SetElemV(a, b, c) => {
            u(a);
            u(b);
            u(c);
        }
        LOp::CallDirect(_, xs) | LOp::Native(_, xs) | LOp::ConsoleLog(xs) | LOp::NewObj(_, _, xs) | LOp::MakeClosure(_, xs) | LOp::NewArr(xs) | LOp::Rt(_, xs) => xs.iter().for_each(u),
        LOp::EvalMods(_) => {}
        LOp::CallMethodIC(_, a, _, xs) => {
            u(a);
            xs.iter().for_each(u);
        }
        LOp::Call(a, t, xs) => {
            u(a);
            u(t);
            xs.iter().for_each(u);
        }
        LOp::Construct(a, xs, nt, _) => {
            u(a);
            xs.iter().for_each(&mut u);
            u(nt);
        }
        LOp::CallMethodElem(a, b, xs) => {
            u(a);
            u(b);
            xs.iter().for_each(u);
        }
        LOp::Opt(o) => super::lir_opt::operands(o).iter().for_each(u),
    }
}

pub fn frame(f: &LFunc) -> Frame {
    let n = f.tys.len();
    // values defined by an instruction; block parameters are conservatively pointers
    let mut may_ptr = vec![true; n];
    let mut boxed = vec![false; n];
    let mut box_src = vec![u32::MAX; n];
    let mut modkey = vec![false; n];
    let mut nsets = 0;
    let (mut nargs, mut ncells, mut niters, mut kv) = (0usize, 0usize, 0usize, false);
    for b in &f.blocks {
        for i in &b.insts {
            boxed[i.dst as usize] = matches!(i.op, LOp::BoxF64(_));
            modkey[i.dst as usize] = !f.is_init && matches!(i.op, LOp::LoadMod(_)) && f.tys[i.dst as usize] == LTy::V;
            if let LOp::BoxF64(x) = i.op {
                box_src[i.dst as usize] = x;
            }
            may_ptr[i.dst as usize] = f.tys[i.dst as usize] == LTy::Cell || (f.tys[i.dst as usize] == LTy::V && op_may_ptr(&i.op));
            match &i.op {
                LOp::NewArr(a) if a.len() <= 2 => {}
                LOp::ConsoleLog(a) | LOp::NewArr(a) | LOp::Call(_, _, a) | LOp::Construct(_, a, _, _) | LOp::CallMethodIC(_, _, _, a) | LOp::CallMethodElem(_, _, a) | LOp::NewObj(_, _, a) => {
                    nargs = nargs.max(a.len())
                }
                LOp::MakeClosure(_, c) => ncells = ncells.max(c.len()),
                LOp::Opt(super::lir_opt::OOp::SmallSetNew(n)) => nsets = nsets.max(*n as usize + 1),
                LOp::Opt(super::lir_opt::OOp::IterHere(n, ..)) => niters = niters.max(*n as usize + 1),
                LOp::Opt(super::lir_opt::OOp::IterHereKV(n, ..)) => {
                    niters = niters.max(*n as usize + 1);
                    kv = true;
                }
                _ => {}
            }
        }
    }
    // A resumable function restores only the values live at the resume block: a boxed double used in another block than its
    // box may be used after a suspension, when the double's C variable holds nothing (the double itself is not live there).
    if f.gk != crate::hir::GenKind::None {
        let mut def = vec![usize::MAX; n];
        for (bi, b) in f.blocks.iter().enumerate() {
            b.insts.iter().for_each(|i| def[i.dst as usize] = bi);
        }
        let mut us = Vec::new();
        for (bi, b) in f.blocks.iter().enumerate() {
            for i in &b.insts {
                us.clear();
                uses(f, &i.op, &mut us);
                for &x in &us {
                    if x < n && def[x] != bi {
                        box_src[x] = u32::MAX;
                    }
                }
            }
        }
    }
    Frame { names: (0..n).map(|v| format!("v{v}")).collect(), nparams: f.nparams, ncaptures: f.ncaptures, nargs, ncells, niters, nsets, kv, locals_e: (0..f.locals.len()).map(|i| format!("l{i}")).collect(), may_ptr, boxed, box_src, modkey }
}

impl Frame {
    pub fn v(&self, a: LVal) -> &str {
        &self.names[a as usize]
    }
    pub fn this(&self) -> String {
        "this_".to_string()
    }
    pub fn new_target(&self) -> String {
        "nt_".to_string()
    }
    pub fn param(&self, i: u32) -> String {
        debug_assert!(i < self.nparams);
        format!("a{i}")
    }
    pub fn local(&self, i: u32) -> &str {
        &self.locals_e[i as usize]
    }
    pub fn env(&self, i: u32) -> String {
        debug_assert!(i < self.ncaptures);
        format!("((TsnV *)(uintptr_t)env[{i}])")
    }
    /// `A_[0] = x, A_[1] = y, ` — the values copied into the argument area; `A_` then names the array
    pub fn arg_copies(&self, vals: &[LVal]) -> String {
        vals.iter().enumerate().map(|(i, a)| format!("A_[{i}] = {}, ", self.v(*a))).collect()
    }
    pub fn arg_array(&self) -> String {
        "A_".to_string()
    }
    /// A closure's environment with captured values (mir_capval.rs): the copies into `C_` (a value travels as the word
    /// itself) and the mask of the value slots (TsnFn2.vmask: the collector visits those as values, not as cells).
    pub fn env_copies(&self, f: &LFunc, cells: &[LVal]) -> (String, u32) {
        // (a slot from 32 on is never by value, mir_capval.rs; `vm >> i` with i >= 32 would wrap in a release build)
        let vm = cells.iter().enumerate().filter(|(k, c)| *k < 32 && f.tys[**c as usize] == LTy::V).fold(0u32, |m, (k, _)| m | 1 << k);
        let s = cells.iter().enumerate().map(|(i, c)| if vm.checked_shr(i as u32).unwrap_or(0) & 1 != 0 { format!("C_[{i}] = (TsnV *)(uintptr_t){}, ", self.v(*c)) } else { format!("C_[{i}] = {}, ", self.v(*c)) }).collect();
        (s, vm)
    }
    pub fn cell_array(&self) -> String {
        "C_".to_string()
    }
    /// declarations of the argument areas at function entry
    pub fn prologue(&self) -> String {
        let mut o = String::new();
        if self.nargs > 0 {
            o.push_str(&format!("  TsnV A_[{}];\n", self.nargs));
        }
        if self.nsets > 0 {
            o.push_str(&format!("  TsnV S_[{}][2];\n", self.nsets));
        }
        if self.niters > 0 {
            o.push_str(&format!("  TsnIter2 I_[{}];\n", self.niters));
            if self.kv {
                o.push_str(&format!("  uint64_t KV_[{}][TSN2_KV_WORDS] __attribute__((aligned(16)));\n", self.niters));
            }
        }
        if self.ncells > 0 {
            o.push_str(&format!("  TsnV *C_[{}];\n", self.ncells));
        }
        o
    }
    /// a store of value `v` into the heap needs the card barrier
    pub fn needs_wb(&self, v: LVal) -> bool {
        self.may_ptr[v as usize]
    }
}
