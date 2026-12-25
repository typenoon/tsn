//! `--backend=forge` (spike): a function's LIR straight to Forge IR (github.com/0xtlt/forge), compiled to an object file
//! without a C compiler. Mixed mode: a function this lowering covers is compiled by Forge; any other stays C (`emit_c`)
//! in the program's glue unit, which also keeps everything `link` makes (constants, inline caches, shapes, tables, entries,
//! `main`). The two meet through the C ABI:
//!   - Forge-compiled `f_<id>` are defined in the object; the glue declares them `extern` (`strip`).
//!   - Forge code names the glue's file-scope definitions by their own names (`ic…`, `ks_…`, `g_…`, `P_…`, `ct_…`, other
//!     `f_`/`e_`): the glue makes the ones it names hidden globals instead of `static` (`glue`; the program's functions
//!     all, through TSN2_UFN). An element of a function's cache array (`pic<site>`, a C macro) is the array plus an offset
//!     (`object`). No symbol aliases, no linker script: the same on ELF and Mach-O. Constants that are only C expressions
//!     (`TSN2_FNWORD(cap_, ln_)`) get a hidden variable `fxw_<id>`.
//!   - the runtime's `static inline` helpers are called through their extern wrappers `tsn2x_*` (tools/forge/gen_shim.py,
//!     in libtsn_rt.a with the runtime unit); its other functions directly.
//! Layout assumptions about C structures are `_Static_assert`ed in the glue.
use super::super::hir::BinOp;
use super::super::lir::{LExc, LFunc, LOp, LTerm, LTy, LVal, Strings};
use super::{emit_gc, exc, fname, gname, kname, nmname, site};
use forge_ir::builder::{FunctionBuilder, SsaState, Variable};
use forge_ir::{BinaryOp, Block, DataKind, FloatCC, FuncId, Function, IntCC, Linkage, MemFlags, Module, Signature, StackSlot, Symbol, Type, UnaryOp, Value};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Mutex, OnceLock};
#[path = "emit_forge_hot.rs"]
mod hot;

const UNDEF: i64 = (0xFFF9u64 << 48 | 1) as i64;
const NULL: i64 = (0xFFF9u64 << 48 | 2) as i64;
const FALSE: i64 = (0xFFF9u64 << 48 | 3) as i64;
const TRUE: i64 = (0xFFF9u64 << 48 | 4) as i64;
const STR_TAG: i64 = (0xFFFBu64 << 48) as i64;
/// offsetof(TsnArr2, len), offsetof(TsnObj2, s), offsetof(TsnFn2, env) (rt/tsn2_obj.h): asserted by the glue
const ARR_LEN: i32 = 16;
const OBJ_S: i32 = 8;
const FN_CODE: i32 = 16;
const FN_ENV: i32 = 64;
/// sizeof(TsnIter2) (rt/tsn2_syn.h): asserted by the glue
const ITER_SIZE: u32 = 40;
/// lir_opt.rs NUM_FAST: natives whose number argument is handled inline
const NUM_FAST: &[&str] = &["tsn2_number_call", "tsn2_number_isinteger", "tsn2_number_isnan", "tsn2_number_isfinite", "tsn2_global_isnan", "tsn2_global_isfinite"];
/// the element size of a `pics_<id>` array (TsnPIC2 *, emit_c_site.rs): asserted by the glue
const PIC_SIZE: usize = 8;
/// TsnPICE2 (rt/tsn2_opt.h): hc, p, ep, off
const PICE_P: i32 = 8;
const PICE_EP: i32 = 16;
const PICE_OFF: i32 = 24;
/// TsnArr2.el
const ARR_EL: i32 = 24;
/// TsnHC2.kind
const HC_KIND: i32 = 8;
const HOLE: i64 = (0xFFF9u64 << 48 | 5) as i64;
/// offsetof(TsnPT2, d) (rt/tsn2_srcpos.h, without TSN2_SITELOC): asserted by the glue
const PT_D: i32 = 32;

/// libm functions generated code calls directly (MathFn)
const LIBM: &[&str] = &["floor", "ceil", "trunc", "round", "sqrt", "fabs", "fmin", "fmax", "pow", "fmod", "exp", "log", "sin", "cos", "tan", "atan2", "atan", "asin", "acos", "cbrt", "hypot", "log2", "log10", "expm1", "log1p", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh", "nearbyint", "rint"];

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSN_BACKEND").is_ok_and(|v| v == "forge"))
}

/// Names of the runtime's static inline helpers (wrapped as tsn2x_*) and of its extern functions: $TSN_FORGE_RTSYMS
/// (written next to libtsn_rt.a by tools/forge/build-rt.sh: `x <name>` / `f <name>` lines).
struct RtSyms {
    inline: FxHashSet<String>,
    ext: FxHashSet<String>,
}
fn rtsyms() -> &'static RtSyms {
    static S: OnceLock<RtSyms> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = RtSyms { inline: Default::default(), ext: Default::default() };
        if let Some(t) = std::env::var_os("TSN_FORGE_RTSYMS").and_then(|p| std::fs::read_to_string(p).ok()) {
            for l in t.lines() {
                match l.split_once(' ') {
                    Some(("x", n)) => drop(s.inline.insert(n.to_string())),
                    Some(("f", n)) => drop(s.ext.insert(n.to_string())),
                    _ => {}
                }
            }
        }
        s
    })
}
/// the linkable symbol of runtime function `name`, None when the runtime has none (a macro, or unknown)
fn rt_sym(name: &str) -> Option<String> {
    let s = rtsyms();
    if s.inline.contains(name) {
        Some(format!("tsn2x_{name}"))
    } else if s.ext.contains(name) {
        Some(name.to_string())
    } else {
        None
    }
}

/// The program's Forge side: one module per lowered function (merged at the end), the glue's names they use.
#[derive(Default)]
pub struct Program {
    fns: Vec<(u64, Lowered)>,
    /// f_<id> compiled by Forge
    pub done: FxHashSet<u64>,
    /// functions with a receiver contract whose generic body r_<id> Forge compiled (the entry f_<id> stays C)
    pub rdone: FxHashSet<u64>,
    /// functions whose [[Call]] entry e_<id> Forge compiled (`Lower::entry`)
    pub edone: FxHashSet<u64>,
    /// ... and [[Construct]] entry c_<id>
    pub cdone: FxHashSet<u64>,
    /// the regular expression matchers taken out of the glue (`glue`): (name, C unit), compiled apart (`rx_units`)
    pub rx: Vec<(String, String)>,
    /// the glue's functions taken out of it (`glue`, emit_forge_hot.rs): C units compiled optimized apart
    pub hot: Vec<String>,
    /// a large cold glue's definitions (its data, its run-once code: `glue`, emit_forge_hot.rs `split_cold`): units
    /// compiled at -O0 in parallel
    pub cold: Vec<String>,
    /// linker-script lines `glue` adds (names the C defines as array elements)
    /// `pic<site>` -> (its cache array `pics_<id>`, element index): `glue` reads them from the C, `object` resolves them
    elems: FxHashMap<String, (String, usize)>,
    /// coverage: (functions, instructions) lowered / total; reasons of fallbacks
    pub stats: Stats,
}
#[derive(Default, Debug)]
pub struct Stats {
    pub fns: usize,
    pub fns_forge: usize,
    pub insts: usize,
    pub insts_forge: usize,
    /// instructions of Forge functions done by a C thunk in the glue unit (`Lower::thunk`), by operation
    pub thunks: FxHashMap<String, usize>,
    pub why: FxHashMap<String, usize>,
}

pub fn program() -> &'static Mutex<Program> {
    static P: OnceLock<Mutex<Program>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// Lower `f` if it is covered; record the outcome. Called once per function unit (units.rs compile_fn).
pub fn try_function(f: &LFunc, strs: &Strings) {
    let n: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
    // (bisection: TSN_FORGE_ONLY / TSN_FORGE_SKIP = comma-separated function ids in hex)
    let id = format!("{:016x}", f.id.0);
    let listed = |var: &str| std::env::var(var).ok().map(|l| l.split(',').any(|x| x == id));
    let r = if listed("TSN_FORGE_ONLY") == Some(false) || listed("TSN_FORGE_SKIP") == Some(true) { Err("skipped".to_string()) } else { Lower::run(f, strs) };
    if std::env::var("TSN_FORGE_STATS").is_ok_and(|v| v == "2") {
        eprintln!("forge fn {id} {} {}", f.name, match &r { Ok(_) => "ok", Err(e) => e });
    }
    let mut p = program().lock().unwrap();
    p.stats.fns += 1;
    p.stats.insts += n;
    match r {
        Ok(l) => {
            p.stats.fns_forge += 1;
            p.stats.insts_forge += n;
            for t in &l.thunked {
                *p.stats.thunks.entry(t.clone()).or_default() += 1;
            }
            p.done.insert(f.id.0);
            p.fns.push((f.id.0, l));
        }
        Err(why) => *p.stats.why.entry(why).or_default() += 1,
    }
}

fn ir_ty(t: LTy) -> Type {
    match t {
        LTy::F64 => Type::F64,
        LTy::Bool => Type::I8,
        LTy::V | LTy::Cell | LTy::I64 => Type::I64,
        LTy::I32 => Type::I32,
    }
}

/// C signature letters of runtime calls: v TsnV, p pointer, d double, b bool, i int32 / uint32, _ void (result only)
fn sig_of(params: &str, ret: char) -> Signature {
    let t = |c: char| match c {
        'v' | 'p' => Type::I64,
        'd' => Type::F64,
        'b' => Type::I8,
        'i' => Type::I32,
        _ => unreachable!(),
    };
    let ps: Vec<Type> = params.chars().map(t).collect();
    let rs: Vec<Type> = if ret == '_' { vec![] } else { vec![t(ret)] };
    let mut s = Signature::new(&ps, &rs);
    for (p, c) in s.params.iter_mut().zip(params.chars()) {
        if c == 'b' {
            p.ext = forge_ir::ArgExt::Zext;
        }
    }
    s
}

struct Lowered {
    module: Module,
    /// C thunks (definitions) the glue unit adds; the operations they do
    thunks: Vec<String>,
    thunked: Vec<String>,
    /// the generic body r_<id> of a receiver-contract function (not f_<id>), or a generator's resumable body
    rcon: bool,
    /// ... and a generator's entry f_<id> too
    fwrap: bool,
    /// the [[Call]] entry e_<id> is Forge's too (`entry`)
    entry: bool,
    /// ... and the [[Construct]] entry c_<id>
    centry: bool,
    refs: FxHashSet<String>,
    words: FxHashSet<u64>,
}

struct Lower<'a> {
    f: &'a LFunc,
    strs: &'a Strings,
    fr: emit_gc::Frame,
    m: Module,
    refs: FxHashSet<String>,
    words: FxHashSet<u64>,
    vals: Vec<Option<Value>>,
    blocks: Vec<Block>,
    params: Vec<Value>,
    /// the argument area A_ / cell area C_ (one stack slot each, sized for the largest use)
    args: Option<StackSlot>,
    cells: Option<StackSlot>,
    /// iteration records I_[n] (OOp::IterHere): a frame slot each
    iters: FxHashMap<u32, StackSlot>,
    sets: FxHashMap<u32, StackSlot>,
    /// the function's mutable locals (scalar-replaced fields, module variables): builder variables
    locals: Vec<Variable>,
    thunks: Vec<String>,
    thunked: Vec<String>,
    /// emit_c_cold.rs: which blocks a loop runs (the hot variants of some operations), run-once functions
    hot: bool,
    once: bool,
    /// values that are the constant undefined / null (`x == null`: a nullish test, as gcc folds tsn2_looseeq)
    nullc: Vec<bool>,
    /// an import declared with another signature elsewhere in the program
    sig_clash: Option<String>,
    /// a generator / async function's resumable body r_<id> (emit_c_exc.rs Machine)
    gs: Option<Gen>,
}

/// The resumable body's state: its parameters (frame, resume kind, resume value), the suspensions (Machine::layout),
/// the values live across a suspension as builder variables (the dispatch enters their resume blocks from the frame, so
/// their definitions no longer dominate their uses), the live values at each block's entry
struct Gen {
    gf: Value,
    rk: Value,
    rv: Value,
    states: Vec<(u32, u32, Vec<(LVal, usize)>)>,
    vars: FxHashMap<LVal, Variable>,
    live: Vec<FxHashSet<LVal>>,
}
/// offsetof(TsnGFrame2, state / why / s) (rt/tsn2_async.h; glue static asserts)
const GF_ENV: i32 = 8;
const GF_THIS: i32 = 16;
const GF_STATE: i32 = 24;
const GF_WHY: i32 = 28;
const GF_S: i32 = 40;

fn sigs() -> &'static Mutex<FxHashMap<String, Signature>> {
    static S: OnceLock<Mutex<FxHashMap<String, Signature>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

type R<T> = Result<T, String>;
fn no<T>(why: impl Into<String>) -> R<T> {
    Err(why.into())
}

impl<'a> Lower<'a> {
    fn run(f: &'a LFunc, strs: &'a Strings) -> R<Lowered> {
        precheck(f, strs)?;
        let fr = emit_gc::frame(f);
        let mut l = Lower { f, strs, fr, m: Module::new(), refs: Default::default(), words: Default::default(), vals: vec![None; f.tys.len()], blocks: vec![], params: vec![], args: None, cells: None, iters: Default::default(), sets: Default::default(), locals: vec![], thunks: vec![], thunked: vec![], hot: false, once: false, nullc: vec![false; f.tys.len()], sig_clash: None, gs: None };
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if matches!(i.op, LOp::ConstUndef | LOp::ConstNull) {
                l.nullc[i.dst as usize] = true;
            }
        }
        let mach = exc::Machine::new(f);
        if mach.is_some() && f.rty != LTy::V {
            return no("generator result");
        }
        // (a generator's body: r_<id>(frame, resume kind, resume value); its entry f_<id> stays C, as a receiver contract's)
        let sig = if mach.is_some() { Signature::new(&[Type::I64, Type::I32, Type::I64], &[Type::I64]) } else { l.fn_sig(&f.ptys, f.rty) };
        // a receiver contract (emit_c.rs rcon_entry): the entry (check, then the clone) stays C, Forge compiles the
        // generic body r_<id> the entry calls after a failed check
        let name = if f.rcon.is_some() || mach.is_some() { format!("r_{:016x}", f.id.0) } else { fname(f.id) };
        let id = l.m.declare_func(&name, sig.clone(), Linkage::Hidden);
        let mut func = Function::new(name, sig.clone());
        let nargs = f.blocks.iter().flat_map(|b| &b.insts).map(|i| arg_count(&i.op)).max().unwrap_or(0);
        let ncells = f.blocks.iter().flat_map(|b| &b.insts).map(|i| if let LOp::MakeClosure(_, c) = &i.op { c.len() } else { 0 }).max().unwrap_or(0);
        if nargs > 0 {
            l.args = Some(func.create_stack_slot(8 * nargs as u32, 8));
        }
        if ncells > 0 {
            l.cells = Some(func.create_stack_slot(8 * ncells as u32, 8));
        }
        let mut ssa = SsaState::default();
        {
            let mut b = FunctionBuilder::new(&mut func, &mut ssa);
            let entry = b.create_block();
            b.switch_to_block(entry);
            if let Some(m) = &mach {
                // the frame's entry values: env, this, the parameters after the saved slots (as TsnV)
                let (gf, rk, rv) = (b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I32), b.append_block_param(entry, Type::I64));
                let (states, nslots) = m.layout();
                if f.ptys.iter().any(|t| *t != LTy::V) {
                    return no("generator parameter");
                }
                let mut ps = vec![b.load(Type::I64, MemFlags::trusted(), gf, GF_ENV), b.load(Type::I64, MemFlags::trusted(), gf, GF_THIS), b.iconst(Type::I64, UNDEF)];
                for i in 0..f.nparams as usize {
                    ps.push(b.load(Type::I64, MemFlags::trusted(), gf, GF_S + 8 * (nslots + i) as i32));
                }
                l.params = ps;
                let mut st = Vec::new();
                let mut vars = FxHashMap::default();
                for (r, k, vs) in states {
                    if vs.iter().any(|v| v.2.is_some()) {
                        return no("generator iteration record");
                    }
                    if !f.blocks[*r as usize].params.is_empty() {
                        return no("generator resume params");
                    }
                    for v in vs {
                        vars.entry(v.0).or_insert_with(|| b.declare_var(ir_ty(f.tys[v.0 as usize])));
                    }
                    st.push((*r, *k, vs.iter().map(|v| (v.0, v.1)).collect()));
                }
                l.gs = Some(Gen { gf, rk, rv, states: st, vars, live: exc::live_in(f) });
            } else {
                let mut ps = vec![b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I64)];
                for t in &f.ptys {
                    ps.push(b.append_block_param(entry, ir_ty(*t)));
                }
                l.params = ps;
            }
            // locals start zeroed (C leaves them indeterminate; nothing reads one before a store)
            for t in &f.locals {
                let ty = ir_ty(*t);
                let var = b.declare_var(ty);
                let z = if ty == Type::F64 { b.f64const(0.0) } else { b.iconst(ty, 0) };
                b.def_var(var, z);
                l.locals.push(var);
            }
            for blk in &f.blocks {
                let nb = b.create_block();
                for &p in &blk.params {
                    let v = b.append_block_param(nb, ir_ty(f.tys[p as usize]));
                    l.vals[p as usize] = Some(v);
                }
                l.blocks.push(nb);
            }
            let first = l.blocks[0];
            match l.gs.take() {
                None => {
                    if let Some((clone, kinds, ptys, rty, _)) = &f.hint {
                        l.hint_entry(&mut b, *clone, kinds, ptys, *rty, first)?;
                    } else {
                        b.jump(first, &[]);
                    }
                }
                Some(g) => {
                    // why = 0; dispatch on the resume point: 0 the start, k the restore of suspension k's values
                    let z = b.iconst(Type::I32, 0);
                    b.store(MemFlags::trusted(), z, g.gf, GF_WHY);
                    let state = b.load(Type::I32, MemFlags::trusted(), g.gf, GF_STATE);
                    let mut cases = vec![(0u64, first)];
                    let mut restores = Vec::new();
                    for (r, k, _) in &g.states {
                        let rb = b.create_block();
                        cases.push((*k as u64, rb));
                        restores.push((rb, *r, *k));
                    }
                    let bad = b.create_block();
                    b.switch(state, &cases, bad);
                    b.switch_to_block(bad);
                    b.trap(1);
                    for (rb, r, k) in restores {
                        b.switch_to_block(rb);
                        let vs = &g.states.iter().find(|s| s.1 == k).unwrap().2;
                        for &(v, i) in vs {
                            let t = f.tys[v as usize];
                            let off = GF_S + 8 * i as i32;
                            let x = match t {
                                LTy::F64 => b.load(Type::F64, MemFlags::trusted(), g.gf, off),
                                LTy::I32 | LTy::I64 => {
                                    let d = b.load(Type::F64, MemFlags::trusted(), g.gf, off);
                                    b.unary(UnaryOp::FToSSat, ir_ty(t), d)
                                }
                                LTy::Bool => b.load(Type::I8, MemFlags::trusted(), g.gf, off),
                                LTy::V | LTy::Cell => b.load(Type::I64, MemFlags::trusted(), g.gf, off),
                            };
                            b.def_var(g.vars[&v], x);
                        }
                        b.jump(l.blocks[r as usize], &[]);
                    }
                    l.gs = Some(g);
                }
            }
            // (reverse postorder: a value's definition is lowered before its uses in the blocks it dominates)
            let order = rpo(f);
            let mut reached = vec![false; f.blocks.len()];
            for &bi in &order {
                reached[bi] = true;
            }
            for bi in (0..f.blocks.len()).filter(|&bi| !reached[bi]) {
                b.switch_to_block(l.blocks[bi]);
                b.trap(1);
            }
            let cold = super::cold::Cold::new(f);
            l.once = cold.is_once();
            for bi in order {
                let blk = &f.blocks[bi];
                b.switch_to_block(l.blocks[bi]);
                l.hot = cold.hot(bi);
                // (a resumable body: the values live across a suspension, from their variables)
                if let Some(g) = &l.gs {
                    for &p in &blk.params {
                        if let Some(&var) = g.vars.get(&p) {
                            b.def_var(var, l.vals[p as usize].unwrap());
                        }
                    }
                    let mut lv: Vec<LVal> = g.live[bi].iter().copied().filter(|v| g.vars.contains_key(v) && !blk.params.contains(v)).collect();
                    lv.sort();
                    for v in lv {
                        l.vals[v as usize] = Some(b.use_var(g.vars[&v]));
                    }
                }
                for i0 in &blk.insts {
                    // (the instruction as emit_c emits it in this block: emit_c_cold.rs)
                    let ic = cold.inst(i0, bi);
                    let i: &super::super::lir::LInst = &ic;
                    let at = b.func.insts.len();
                    let k = f.locs.iter().position(|l| l.off == i.src);
                    // a type check (lir_typechk.rs): its own way out on the failing side
                    if let LOp::Opt(super::super::lir_opt::OOp::TyChk(t, x, tf)) = &i.op {
                        let v = l.tychk(&mut b, i, *t, *x, *tf)?;
                        l.vals[i.dst as usize] = Some(v);
                        continue;
                    }
                    let v = l.inst(&mut b, i)?;
                    // (a runtime signature that disagrees with the LIR's representation: not lowered, never miscompiled)
                    if b.ty(v) != ir_ty(f.tys[i.dst as usize]) {
                        return no(format!("ty:{}", op_name(&i.op)));
                    }
                    l.vals[i.dst as usize] = Some(v);
                    if let Some(var) = l.gs.as_ref().and_then(|g| g.vars.get(&i.dst)) {
                        b.def_var(*var, v);
                    }
                    l.check(&mut b, i)?;
                    // Error.stack: the instructions of this one stand for its location k (line k + 1 of `<fn>.forge`;
                    // rt/tsn2_stack.h reads such rows as indices into the function's position table)
                    if let Some(k) = k {
                        let n = b.func.insts.len();
                        if b.func.locs.len() < n {
                            b.func.locs.resize(n, 0);
                        }
                        let loc = forge_ir::pack_loc(0, k as u32 + 1, 0);
                        for j in at..n {
                            b.func.locs[j] = loc;
                        }
                    }
                }
                l.term(&mut b, &blk.term)?;
            }
            b.seal_all_blocks();
            b.finalize();
        }
        if let Some(n) = l.sig_clash.take() {
            return no(format!("sig:{n}"));
        }
        l.m.define_func(id, func);
        // a generator / async function's entry f_<id> (emit_c_exc.rs Machine::entry): a new frame for r_<id> handed to the
        // driver of its kind; then its [[Call]] / [[Construct]] entries call that f_ as any function's
        let mut fwrap = None;
        if let Some(m) = &mach {
            let fsig = l.fn_sig(&f.ptys, f.rty);
            let fid = l.m.declare_func(&fname(f.id), fsig.clone(), Linkage::Hidden);
            let mut wf = Function::new(fname(f.id), fsig.clone());
            let slot = (f.nparams > 0).then(|| wf.create_stack_slot(8 * f.nparams, 8));
            let mut ssa = SsaState::default();
            {
                let mut b = FunctionBuilder::new(&mut wf, &mut ssa);
                let entry = b.create_block();
                b.switch_to_block(entry);
                let mut ps = Vec::new();
                for _ in 0..3 + f.nparams {
                    ps.push(b.append_block_param(entry, Type::I64));
                }
                let args = match slot {
                    Some(sl) => {
                        let base = b.stack_addr(sl, 0);
                        for i in 0..f.nparams as usize {
                            b.store(MemFlags::trusted(), ps[3 + i], base, 8 * i as i32);
                        }
                        base
                    }
                    None => b.iconst(Type::I64, 0),
                };
                let body = b.symbol_addr(Symbol::Func(id), 0);
                let np = b.iconst(Type::I32, f.nparams as i64);
                let ns = b.iconst(Type::I32, m.layout().1 as i64);
                let r = if f.gk == super::super::hir::GenKind::Generator {
                    // (the generator object and its frame are one block)
                    l.rt(&mut b, "tsn2_gen_new", "ppvipi", 'v', &[body, ps[0], ps[1], np, args, ns])?
                } else {
                    let gf = l.rt(&mut b, "tsn2_gframe_new", "ppvipi", 'p', &[body, ps[0], ps[1], np, args, ns])?;
                    let start = if f.gk == super::super::hir::GenKind::Async { "tsn2_async_start" } else { "tsn2_agen_start" };
                    l.rt(&mut b, start, "p", 'v', &[gf])?
                };
                b.ret(&[r]);
                b.seal_all_blocks();
                b.finalize();
            }
            l.m.define_func(fid, wf);
            fwrap = Some((fid, fsig));
        }
        if let Some(r) = f.rcon.as_ref().filter(|r| !r.count && mach.is_none()) {
            fwrap = Some(l.rcon_entry(r, id)?);
        }
        let (entry, centry) = match (&fwrap, entry_on()) {
            (_, false) => (false, false),
            (None, true) if f.rcon.is_none() => l.entry(id, &sig)?,
            (None, true) => (false, false),
            (Some((fid, fsig)), true) => l.entry(*fid, fsig)?,
        };
        l.m.decls.debug = Some(Box::new(forge_ir::DebugInfo {
            producer: "tsn".into(),
            name: format!("{}.forge", fname(f.id)),
            comp_dir: String::new(),
            files: vec![format!("{}.forge", fname(f.id))],
            funcs: vec![forge_ir::DebugFunc { func: id, name: f.name.clone(), linkage_name: fname(f.id), file: 0, line: 1 }],
        }));
        forge_ir::verify::verify_module(&l.m).map_err(|e| format!("verify: {e}"))?;
        Ok(Lowered { module: l.m, thunks: l.thunks, thunked: l.thunked, rcon: f.rcon.is_some() || mach.is_some(), fwrap: fwrap.is_some(), entry, centry, refs: l.refs, words: l.words })
    }

    /// The [[Call]] entry e_<id> and the [[Construct]] entry c_<id> (emit_c.rs `entry`): missing arguments undefined, extra
    /// ones dropped, each fixed one brought to the direct entry's representation, a rest parameter an array of the rest
    /// (tsn2_rest_args; emit_c's stack array for one only read is not done here), the result boxed. A class's [[Call]]
    /// throws (tsn2_e_class). Their C ones were a function each in the glue. Returns (e_ done, c_ done).
    fn entry(&mut self, fid: FuncId, sig: &Signature) -> R<(bool, bool)> {
        use super::super::hir::FnKind;
        let f = self.f;
        let class = matches!(f.kind, FnKind::ClassBase | FnKind::ClassDerived | FnKind::ClassDerivedDefault);
        let nfixed = if f.rest { f.nparams - 1 } else { f.nparams } as usize;
        // (a representation the unboxing does not know: the C entries stay)
        if f.ptys.iter().take(nfixed).any(|t| matches!(t, LTy::Cell)) || f.rest && f.ptys.last() != Some(&LTy::V) {
            return Ok((false, false));
        }
        let id = f.id.0;
        let esig = Signature::new(&[Type::I64, Type::I64, Type::I32, Type::I64], &[Type::I64]);
        let csig = Signature::new(&[Type::I64, Type::I32, Type::I64, Type::I64], &[Type::I64]);
        // the direct entry's arguments after env / this / new.target: argc > i ? argv[i] : undefined, unboxed; the rest array
        let args = |l: &mut Self, b: &mut FunctionBuilder, argc: Value, argv: Value| -> R<Vec<Value>> {
            let mut av = Vec::new();
            for i in 0..nfixed {
                let (ld, join) = (b.create_block(), b.create_block());
                let a = b.append_block_param(join, Type::I64);
                let u = l.undef(b);
                let more = b.icmp_imm(IntCC::Sgt, argc, i as i64);
                b.brif(more, ld, &[], join, &[u]);
                b.switch_to_block(ld);
                let x = b.load(Type::I64, MemFlags::trusted(), argv, 8 * i as i32);
                b.jump(join, &[x]);
                b.switch_to_block(join);
                av.push(match f.ptys[i] {
                    LTy::V => a,
                    LTy::F64 => b.unary(UnaryOp::Bitcast, Type::F64, a),
                    LTy::I32 => {
                        let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                        b.unary(UnaryOp::FToSSat, Type::I32, d)
                    }
                    LTy::I64 => {
                        let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                        b.unary(UnaryOp::FToSSat, Type::I64, d)
                    }
                    LTy::Bool => b.icmp_imm(IntCC::Eq, a, TRUE),
                    LTy::Cell => unreachable!(),
                });
            }
            if f.rest {
                let from = b.iconst(Type::I32, nfixed as i64);
                av.push(l.rt(b, "tsn2_rest_args", "ipi", 'v', &[argc, argv, from])?);
            }
            Ok(av)
        };
        let rt: Vec<Type> = sig.returns.iter().map(|r| r.ty).collect();
        // e_<id>(self, this, argc, argv)
        let name = format!("e_{id:016x}");
        let eid = self.m.declare_func(&name, esig.clone(), Linkage::Hidden);
        let mut func = Function::new(name, esig);
        let mut ssa = SsaState::default();
        {
            let mut b = FunctionBuilder::new(&mut func, &mut ssa);
            let entry = b.create_block();
            b.switch_to_block(entry);
            let (sf, this, argc, argv) = (b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I32), b.append_block_param(entry, Type::I64));
            let r = if class {
                self.rt(&mut b, "tsn2_e_class", "p", 'v', &[sf])?
            } else if super::entry_shared::eligible(f) {
                // Keep the unique e_ address (Function.prototype.toString) and share the argument unpacking.
                let direct = b.symbol_addr(Symbol::Func(fid), 0);
                self.rt(&mut b, &format!("tsn2_e{}", f.nparams), "pvipp", 'v', &[sf, this, argc, argv, direct])?
            } else {
                // env = self ? self->env : NULL (TsnFn2's env is its trailing array)
                let z = b.iconst(Type::I64, 0);
                let nz = b.icmp_imm(IntCC::Ne, sf, 0);
                let e = b.iadd_imm(sf, FN_ENV as i64);
                let env = b.select(nz, e, z);
                let mut av = vec![env, this, self.undef(&mut b)];
                av.extend(args(self, &mut b, argc, argv)?);
                let call = b.call(fid, &av, &rt);
                let r = b.func.first_result(call);
                self.box_as(&mut b, f.rty, r)?
            };
            b.ret(&[r]);
            b.seal_all_blocks();
            b.finalize();
        }
        self.m.define_func(eid, func);
        // c_<id>(self, argc, argv, new.target) (none: a plain constructor's is the runtime's, tsn2_plain_ctor)
        let ctor = match f.kind {
            FnKind::Normal => !super::plain_ctor(f),
            FnKind::ClassBase | FnKind::ClassDerived | FnKind::ClassDerivedDefault => true,
            _ => false,
        };
        if !ctor {
            return Ok((true, false));
        }
        let name = format!("c_{id:016x}");
        let cid = self.m.declare_func(&name, csig.clone(), Linkage::Hidden);
        let mut func = Function::new(name, csig);
        let mut ssa = SsaState::default();
        {
            let mut b = FunctionBuilder::new(&mut func, &mut ssa);
            let entry = b.create_block();
            b.switch_to_block(entry);
            let (sf, argc, argv, nt) = (b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I32), b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I64));
            let env = b.iadd_imm(sf, FN_ENV as i64);
            match f.kind {
                // this = OrdinaryCreateFromConstructor(newTarget); an object result wins
                FnKind::Normal | FnKind::ClassBase => {
                    let this = self.rt(&mut b, "tsn2_ordinary_create", "v", 'v', &[nt])?;
                    let mut av = vec![env, this, nt];
                    av.extend(args(self, &mut b, argc, argv)?);
                    let call = b.call(fid, &av, &rt);
                    let r = b.func.first_result(call);
                    let r = self.box_as(&mut b, f.rty, r)?;
                    let sh = b.iconst(Type::I64, 48);
                    let t = b.ushr(r, sh);
                    let isobj = b.icmp_imm(IntCC::Eq, t, 0xFFFC);
                    let x = b.select(isobj, r, this);
                    b.ret(&[x]);
                }
                // this is bound by super() inside; the body returns the result
                FnKind::ClassDerived => {
                    let mut av = vec![env, self.undef(&mut b), nt];
                    av.extend(args(self, &mut b, argc, argv)?);
                    let call = b.call(fid, &av, &rt);
                    let r = b.func.first_result(call);
                    let r = self.box_as(&mut b, f.rty, r)?;
                    b.ret(&[r]);
                }
                // constructor(...args) { super(...args); } then the field initializers (the body) on this; not when super() threw
                _ => {
                    let this = self.rt(&mut b, "tsn2_super_construct", "pipv", 'v', &[sf, argc, argv, nt])?;
                    let g = self.import_data_b(&mut b, "tsn2_pend");
                    let p = b.load(Type::I8, MemFlags::trusted(), g, 0);
                    let (out, cont) = (b.create_block(), b.create_block());
                    b.brif(p, out, &[], cont, &[]);
                    b.switch_to_block(out);
                    let u = self.undef(&mut b);
                    b.ret(&[u]);
                    b.switch_to_block(cont);
                    let av = vec![env, this, nt];
                    b.call(fid, &av, &rt);
                    b.ret(&[this]);
                }
            }
            b.seal_all_blocks();
            b.finalize();
        }
        self.m.define_func(cid, func);
        Ok((true, true))
    }
    fn fn_sig(&self, ptys: &[LTy], rty: LTy) -> Signature {
        let mut ps = vec![Type::I64, Type::I64, Type::I64];
        ps.extend(ptys.iter().map(|t| ir_ty(*t)));
        let mut s = Signature::new(&ps, &[ir_ty(rty)]);
        for (p, t) in s.params.iter_mut().skip(3).zip(ptys) {
            if *t == LTy::Bool {
                p.ext = forge_ir::ArgExt::Zext;
            }
        }
        if rty == LTy::Bool {
            s.returns[0].ext = forge_ir::ArgExt::Zext;
        }
        s
    }

    fn v(&self, x: LVal) -> R<Value> {
        self.vals[x as usize].ok_or_else(|| "value before definition".to_string())
    }
    fn ty(&self, x: LVal) -> LTy {
        self.f.tys[x as usize]
    }

    /// the address of a glue definition, plus `off`
    fn glue_addr(&mut self, b: &mut FunctionBuilder, name: &str, off: i32) -> Value {
        self.refs.insert(name.to_string());
        let d = self.m.declare_data(name, Linkage::Import, DataKind::Writable);
        b.symbol_addr(Symbol::Data(d), off)
    }
    fn import_fn(&mut self, name: &str, sig: Signature) -> FuncId {
        // (one signature per symbol in the whole program: the merge requires it; a disagreement fails this function)
        let mut reg = sigs().lock().unwrap();
        match reg.get(name) {
            Some(s) if *s != sig => self.sig_clash = Some(name.to_string()),
            Some(_) => {}
            None => drop(reg.insert(name.to_string(), sig.clone())),
        }
        self.m.declare_func(name, sig, Linkage::Import)
    }
    fn call(&mut self, b: &mut FunctionBuilder, name: &str, sig: Signature, args: &[Value]) -> Option<Value> {
        if prof_on() {
            // TSN_FORGE_PROF=1: a counter per callee (the glue prints them at exit)
            let k = prof_index(name);
            let d = self.m.declare_data("fxprof", Linkage::Import, DataKind::Writable);
            let a = b.symbol_addr(Symbol::Data(d), 8 * k as i32);
            let n = b.load(Type::I64, MemFlags::trusted(), a, 0);
            let n = b.iadd_imm(n, 1);
            b.store(MemFlags::trusted(), n, a, 0);
        }
        let has_ret = !sig.returns.is_empty();
        let rt: Vec<Type> = sig.returns.iter().map(|r| r.ty).collect();
        let id = self.import_fn(name, sig);
        let inst = b.call(id, args, &rt);
        has_ret.then(|| b.func.first_result(inst))
    }
    /// call runtime function `name` (C letters `ps` → `ret`)
    fn rt(&mut self, b: &mut FunctionBuilder, name: &str, ps: &str, ret: char, args: &[Value]) -> R<Value> {
        if inline_on() && ret == 'b' && ps == "v" {
            if let Some(v) = self.pred_inline(b, name, args[0])? {
                return Ok(v);
            }
        }
        if inline_on() && ret == 'b' && ps == "vv" && matches!(name, "tsn2_stricteq" | "tsn2_looseeq") {
            return self.eq_inline(b, name, args[0], args[1]);
        }
        let Some(sym) = rt_sym(name).or_else(|| LIBM.contains(&name).then(|| name.to_string())) else { return no(format!("rt:{name}")) };
        let sig = sig_of(ps, ret);
        if args.len() != sig.params.len() {
            return no(format!("rt arity:{name}"));
        }
        for (idx, (&a, p)) in args.iter().zip(&sig.params).enumerate() {
            let got = b.func.value_type(a);
            if got != p.ty {
                return no(format!("rt type:{name} arg {idx} got {got:?} want {:?}", p.ty));
            }
        }
        let r = self.call(b, &sym, sig, args);
        Ok(r.unwrap_or_else(|| b.iconst(Type::I64, UNDEF)))
    }
    fn undef(&self, b: &mut FunctionBuilder) -> Value {
        b.iconst(Type::I64, UNDEF)
    }
    /// copy values into the argument area A_; its address
    fn argv(&mut self, b: &mut FunctionBuilder, xs: &[LVal]) -> R<Value> {
        // (one area per site: Forge's stack-slot colouring shares them)
        let slot = b.func.create_stack_slot(8 * xs.len().max(1) as u32, 8);
        let base = b.stack_addr(slot, 0);
        for (k, x) in xs.iter().enumerate() {
            let v = self.v(*x)?;
            b.store(MemFlags::trusted(), v, base, 8 * k as i32);
        }
        Ok(base)
    }
    /// interned key pointer k_<hash> of string constant k
    fn key(&mut self, b: &mut FunctionBuilder, k: u32) -> Value {
        let n = kname(&self.strs.list[k as usize]);
        self.glue_addr(b, &format!("ks{}", &n[1..]), 0)
    }
    fn ic(&mut self, b: &mut FunctionBuilder, pre: &str, n: u32) -> Value {
        let s = format!("{pre}{}", site(self.f, n));
        self.glue_addr(b, &s, 0)
    }
    fn bool_v(&self, b: &mut FunctionBuilder, x: Value) -> Value {
        let t = b.iconst(Type::I64, TRUE);
        let f = b.iconst(Type::I64, FALSE);
        b.select(x, t, f)
    }
    fn toi32(&mut self, b: &mut FunctionBuilder, x: Value) -> R<Value> {
        if !inline_on() {
            return self.rt(b, "tsn2_toi32", "d", 'i', &[x]);
        }
        // (rt/tsn2.h tsn2_toi32: the conversion to int64 is exact below 2^63 in magnitude, its low 32 bits ToInt32; Forge's
        // conversion saturates, so INT64_MIN / INT64_MAX are the out-of-range ones, NaN gives 0 = ToInt32(NaN))
        let i = b.unary(UnaryOp::FToSSat, Type::I64, x);
        let m = b.iadd_imm(i, -i64::MAX);
        let ok = b.icmp_imm(IntCC::Ugt, m, 1);
        self.guarded(b, ok, Type::I32, |_, b| Ok(b.unary(UnaryOp::Trunc, Type::I32, i)), |l, b| l.rt(b, "tsn2_toi32", "d", 'i', &[x]))
    }
    /// the double result of a generic operator (`num_op`) on number operands ds
    fn num_op_inline(&mut self, b: &mut FunctionBuilder, name: &str, ds: &[Value]) -> R<Value> {
        let bin = |b: &mut FunctionBuilder, op| b.binary(op, ds[0], ds[1]);
        Ok(match name {
            "tsn2_sub_v" => bin(b, BinaryOp::Fsub),
            "tsn2_mul_v" => bin(b, BinaryOp::Fmul),
            "tsn2_div_v" => bin(b, BinaryOp::Fdiv),
            "tsn2_neg_v" => b.unary(UnaryOp::Fneg, Type::F64, ds[0]),
            "tsn2_tonumeric" => ds[0],
            "tsn2_inc_v" | "tsn2_dec_v" => {
                let one = b.f64const(1.0);
                b.binary(if name == "tsn2_inc_v" { BinaryOp::Fadd } else { BinaryOp::Fsub }, ds[0], one)
            }
            _ => {
                let x = self.toi32(b, ds[0])?;
                let r = if name == "tsn2_bitnot_v" {
                    b.unary(UnaryOp::Bnot, Type::I32, x)
                } else {
                    let y = self.toi32(b, ds[1])?;
                    match name {
                        "tsn2_band_v" => b.band(x, y),
                        "tsn2_bor_v" => b.bor(x, y),
                        "tsn2_bxor_v" => b.bxor(x, y),
                        _ => {
                            let y = b.band_imm(y, 31);
                            match name {
                                "tsn2_shl_v" => b.ishl(x, y),
                                "tsn2_shr_v" => b.sshr(x, y),
                                _ => {
                                    // (>>>: the unsigned 32-bit result)
                                    let u = b.ushr(x, y);
                                    let u = b.unary(UnaryOp::Uext, Type::I64, u);
                                    return Ok(b.unary(UnaryOp::SToF, Type::F64, u));
                                }
                            }
                        }
                    }
                };
                b.unary(UnaryOp::SToF, Type::F64, r)
            }
        })
    }
    /// On x86-64 reuse the rotated tag word to extract the pointer without
    /// materializing a 48-bit mask. Only dereference it on the matching edge.
    /// See 0xtlt/forge#1338.
    fn rotated_obj(b: &mut FunctionBuilder, v: Value) -> (Value, Value) {
        let n = b.iconst(Type::I64, 16);
        let r = b.binary(BinaryOp::Rotl, v, n);
        let tag = b.unary(UnaryOp::Trunc, Type::I16, r);
        (b.icmp_imm(IntCC::Eq, tag, 0xFFFCu16 as i16 as i64), b.ushr(r, n))
    }
    /// Return the object test and an already untagged value when available.
    fn object_test(b: &mut FunctionBuilder, v: Value) -> (Value, Option<Value>) {
        if rotate_obj_on() {
            let (ok, p) = Self::rotated_obj(b, v);
            (ok, Some(p))
        } else {
            let n = b.iconst(Type::I64, 48);
            let tag = b.ushr(v, n);
            (b.icmp_imm(IntCC::Eq, tag, 0xFFFC), None)
        }
    }
    /// Match tsn2p_isfnc without calling the C shim. Check both the tag and the
    /// hidden class before reading TsnFn2.code: even callable proxies take the
    /// existing indirect path. Function objects retain their kind across transitions.
    fn isfnc(&mut self, b: &mut FunctionBuilder, fv: Value, entry: Value) -> R<(Value, Option<Value>)> {
        if !inline_on() || !rotate_obj_on() {
            let ok = self.rt(b, "tsn2p_isfnc", "vp", 'b', &[fv, entry])?;
            return Ok((ok, None));
        }
        let (obj, function, join) = (b.create_block(), b.create_block(), b.create_block());
        let matched = b.append_block_param(join, Type::I8);
        let no = b.iconst(Type::I8, 0);
        let (tagged, p) = Self::rotated_obj(b, fv);
        b.brif(tagged, obj, &[], join, &[no]);
        b.switch_to_block(obj);
        let hc = b.load(Type::I64, MemFlags::trusted(), p, 0);
        let kind = b.load(Type::I16, MemFlags::trusted(), hc, HC_KIND);
        let callable = b.icmp_imm(IntCC::Eq, kind, 1);
        b.brif(callable, function, &[], join, &[no]);
        b.switch_to_block(function);
        let code = b.load(Type::I64, MemFlags::trusted(), p, FN_CODE);
        let same = b.icmp(IntCC::Eq, code, entry);
        b.jump(join, &[same]);
        b.switch_to_block(join);
        Ok((matched, Some(p)))
    }
    /// the runtime's one-value predicates (rt/tsn2.h), inline
    fn pred_inline(&mut self, b: &mut FunctionBuilder, name: &str, v: Value) -> R<Option<Value>> {
        let top = |b: &mut FunctionBuilder| {
            let sh = b.iconst(Type::I64, 48);
            b.ushr(v, sh)
        };
        Ok(Some(match name {
            "tsn2_isnum" => self.isnum(b, v),
            "tsn2_isstr" | "tsn2_isbig" | "tsn2_isobj" | "tsn2_issym" => {
                let t = top(b);
                let tag = match name { "tsn2_isstr" => 0xFFFB, "tsn2_isbig" => 0xFFFA, "tsn2_isobj" => 0xFFFC, _ => 0xFFFD };
                b.icmp_imm(IntCC::Eq, t, tag)
            }
            "tsn2_isbool" => {
                let x = b.icmp_imm(IntCC::Eq, v, TRUE);
                let y = b.icmp_imm(IntCC::Eq, v, FALSE);
                b.bor(x, y)
            }
            "tsn2_nullish" => {
                let x = b.icmp_imm(IntCC::Eq, v, UNDEF);
                let y = b.icmp_imm(IntCC::Eq, v, NULL);
                b.bor(x, y)
            }
            "tsn2_truthy" => {
                // a number: not 0, not NaN; true / an object / a symbol: truthy; a string / BigInt: the runtime's
                let join = b.create_block();
                let r = b.append_block_param(join, Type::I8);
                let num = b.create_block();
                let other = b.create_block();
                let slow = b.create_block();
                let c = self.isnum(b, v);
                b.brif(c, num, &[], other, &[]);
                b.switch_to_block(num);
                let d = b.unary(UnaryOp::Bitcast, Type::F64, v);
                let z = b.f64const(0.0);
                let ne = b.fcmp(FloatCC::Ne, d, z);
                let eq = b.fcmp(FloatCC::Eq, d, d);
                let t = b.band(ne, eq);
                b.jump(join, &[t]);
                b.switch_to_block(other);
                let t = top(b);
                let sb = b.icmp_imm(IntCC::Eq, t, 0xFFFB);
                let bg = b.icmp_imm(IntCC::Eq, t, 0xFFFA);
                let sl = b.bor(sb, bg);
                let fast = b.create_block();
                b.brif(sl, slow, &[], fast, &[]);
                b.switch_to_block(fast);
                let x = b.icmp_imm(IntCC::Eq, v, TRUE);
                let y = b.icmp_imm(IntCC::Ugt, t, 0xFFFB);
                let o = b.bor(x, y);
                b.jump(join, &[o]);
                b.switch_to_block(slow);
                let s = self.call(b, &rt_sym("tsn2_truthy").ok_or("rt:tsn2_truthy")?, sig_of("v", 'b'), &[v]).unwrap();
                b.jump(join, &[s]);
                b.switch_to_block(join);
                r
            }
            // typeof x === "object" / "function" (rt/tsn2_opt.h): the object's kind; a proxy (callable or not) the runtime's
            "tsn2p_tyobj" | "tsn2p_tyfn" => {
                let join = b.create_block();
                let r = b.append_block_param(join, Type::I8);
                let (isobj, slow) = (b.create_block(), b.create_block());
                let (o, p) = Self::object_test(b, v);
                let no = if name == "tsn2p_tyobj" { b.icmp_imm(IntCC::Eq, v, NULL) } else { b.iconst(Type::I8, 0) };
                b.brif(o, isobj, &[], join, &[no]);
                b.switch_to_block(isobj);
                let p = p.unwrap_or_else(|| self.obj(b, v));
                let hc = b.load(Type::I64, MemFlags::trusted(), p, 0);
                let k = b.load(Type::I16, MemFlags::trusted(), hc, HC_KIND);
                let px = b.icmp_imm(IntCC::Eq, k, 8);
                let fast = b.create_block();
                b.brif(px, slow, &[], fast, &[]);
                b.switch_to_block(fast);
                let f = b.icmp_imm(if name == "tsn2p_tyobj" { IntCC::Ne } else { IntCC::Eq }, k, 1);
                b.jump(join, &[f]);
                b.switch_to_block(slow);
                let s = self.call(b, &rt_sym(name).ok_or(format!("rt:{name}"))?, sig_of("v", 'b'), &[v]).unwrap();
                b.jump(join, &[s]);
                b.switch_to_block(join);
                r
            }
            _ => return Ok(None),
        }))
    }
    /// tsn2_stricteq / tsn2_looseeq: two numbers compare as doubles (and for === the same bits are equal); else the runtime's
    fn eq_inline(&mut self, b: &mut FunctionBuilder, name: &str, x: Value, y: Value) -> R<Value> {
        let sym = rt_sym(name).ok_or(format!("rt:{name}"))?;
        let join = b.create_block();
        let r = b.append_block_param(join, Type::I8);
        let nums = b.create_block();
        let other = b.create_block();
        let nx = self.isnum(b, x);
        let ny = self.isnum(b, y);
        let both = b.band(nx, ny);
        b.brif(both, nums, &[], other, &[]);
        b.switch_to_block(nums);
        let dx = b.unary(UnaryOp::Bitcast, Type::F64, x);
        let dy = b.unary(UnaryOp::Bitcast, Type::F64, y);
        let e = b.fcmp(FloatCC::Eq, dx, dy);
        b.jump(join, &[e]);
        b.switch_to_block(other);
        if name == "tsn2_stricteq" {
            // (not two numbers: the same value is equal; else the strings / BigInts test)
            let same = b.icmp(IntCC::Eq, x, y);
            let slow = b.create_block();
            let one = b.iconst(Type::I8, 1);
            let diff = b.create_block();
            b.brif(same, join, &[one], diff, &[]);
            b.switch_to_block(diff);
            // two strings or two BigInts compare in the runtime; any other two different values are not equal
            let sh = b.iconst(Type::I64, 48);
            let tx = b.ushr(x, sh);
            let ty = b.ushr(y, sh);
            let st = b.icmp(IntCC::Eq, tx, ty);
            let sx = b.icmp_imm(IntCC::Eq, tx, 0xFFFB);
            let bx = b.icmp_imm(IntCC::Eq, tx, 0xFFFA);
            let sb = b.bor(sx, bx);
            let need = b.band(st, sb);
            let zero = b.iconst(Type::I8, 0);
            b.brif(need, slow, &[], join, &[zero]);
            b.switch_to_block(slow);
            // two strings of different lengths, or both interned, are different (rt/tsn2.h tsn2_stricteq); else the
            // runtime's out-of-line compare
            if let Some(sl) = rt_sym("tsn2_stricteq_slow") {
                let (strs, cmp) = (b.create_block(), b.create_block());
                b.brif(sx, strs, &[], cmp, &[]);
                b.switch_to_block(strs);
                let (px, py) = (self.obj(b, x), self.obj(b, y));
                let (lx, ly) = (b.load(Type::I32, MemFlags::trusted(), px, 0), b.load(Type::I32, MemFlags::trusted(), py, 0));
                let (ix, iy) = (b.load(Type::I8, MemFlags::trusted(), px, 5), b.load(Type::I8, MemFlags::trusted(), py, 5));
                let dl = b.icmp(IntCC::Ne, lx, ly);
                let bi = b.band(ix, iy);
                let bi = b.icmp_imm(IntCC::Ne, bi, 0);
                let ne = b.bor(dl, bi);
                b.brif(ne, join, &[zero], cmp, &[]);
                b.switch_to_block(cmp);
                let s = self.call(b, &sl, sig_of("vv", 'b'), &[x, y]).unwrap();
                b.jump(join, &[s]);
                b.switch_to_block(join);
                return Ok(r);
            }
        }
        let s = self.call(b, &sym, sig_of("vv", 'b'), &[x, y]).unwrap();
        b.jump(join, &[s]);
        b.switch_to_block(join);
        Ok(r)
    }
    /// `cond ? fast : slow` as blocks (the slow side out of line)
    fn guarded(&mut self, b: &mut FunctionBuilder, cond: Value, ty: Type, fast: impl FnOnce(&mut Self, &mut FunctionBuilder) -> R<Value>, slow: impl FnOnce(&mut Self, &mut FunctionBuilder) -> R<Value>) -> R<Value> {
        let fb = b.create_block();
        let sb = b.create_block();
        b.set_cold(sb);
        let join = b.create_block();
        let r = b.append_block_param(join, ty);
        b.brif(cond, fb, &[], sb, &[]);
        b.switch_to_block(fb);
        let v = fast(self, b)?;
        b.jump(join, &[v]);
        b.switch_to_block(sb);
        let v = slow(self, b)?;
        b.jump(join, &[v]);
        b.switch_to_block(join);
        Ok(r)
    }
    /// a typed array index as int64 (rt/tsn2_bytes.h: an int64 key as it is; a double one when it is an integer, tsn2p_index_of;
    /// a value one when it is such a number); else to `slow`
    fn ta_index(&mut self, b: &mut FunctionBuilder, kv: Value, kt: LTy, slow: forge_ir::Block) -> R<Value> {
        let d = match kt {
            LTy::I64 => return Ok(kv),
            LTy::F64 => kv,
            LTy::V => {
                let ok = self.isnum(b, kv);
                let c = b.create_block();
                b.brif(ok, c, &[], slow, &[]);
                b.switch_to_block(c);
                b.unary(UnaryOp::Bitcast, Type::F64, kv)
            }
            t => return no(format!("ta index {t:?}")),
        };
        let j = b.unary(UnaryOp::FToSSat, Type::I64, d);
        let back = b.unary(UnaryOp::SToF, Type::F64, j);
        let eq = b.fcmp(FloatCC::Eq, back, d);
        let c = b.create_block();
        b.brif(eq, c, &[], slow, &[]);
        b.switch_to_block(c);
        Ok(j)
    }
    /// the address of element k of `ov` when it is a typed array (TsnTA2: hc, s0, ab, off, len, ek) of kind ek with k below its
    /// length; else to `slow`
    fn ta_addr(&mut self, b: &mut FunctionBuilder, ov: Value, k: Value, ek: u32, slow: forge_ir::Block) -> Value {
        let s48 = b_i64(b, 48);
        let top = b.ushr(ov, s48);
        let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
        let c1 = b.create_block();
        b.brif(isobj, c1, &[], slow, &[]);
        b.switch_to_block(c1);
        let p = self.obj(b, ov);
        let hc = b.load(Type::I64, MemFlags::trusted(), p, 0);
        let kind = b.load(Type::I16, MemFlags::trusted(), hc, HC_KIND);
        let isb = b.icmp_imm(IntCC::Eq, kind, TA_K_BYTES);
        let tek = b.load(Type::I32, MemFlags::trusted(), p, TA_EK);
        let ise = b.icmp_imm(IntCC::Eq, tek, ek as i64);
        let c2 = b.create_block();
        let both = b.band(isb, ise);
        b.brif(both, c2, &[], slow, &[]);
        b.switch_to_block(c2);
        let len = b.load(Type::I64, MemFlags::trusted(), p, TA_LEN);
        let inb = b.icmp(IntCC::Ult, k, len);
        let c3 = b.create_block();
        b.brif(inb, c3, &[], slow, &[]);
        b.switch_to_block(c3);
        let ab = b.load(Type::I64, MemFlags::trusted(), p, TA_AB);
        let abp = self.obj(b, ab);
        let base = b.load(Type::I64, MemFlags::trusted(), abp, AB_P);
        let off = b.load(Type::I64, MemFlags::trusted(), p, TA_OFF);
        let at = b.iadd(base, off);
        let sz = ta_size(ek);
        let ko = if sz == 1 { k } else { b.imul_imm(k, sz) };
        b.iadd(at, ko)
    }
    /// the address of byte j of `ov` when it is a DataView of the original class (tsn2_isdv0) with es bytes there; else to `slow`
    fn dv_addr(&mut self, b: &mut FunctionBuilder, ov: Value, j: Value, es: i64, slow: forge_ir::Block) -> Value {
        let s48 = b_i64(b, 48);
        let top = b.ushr(ov, s48);
        let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
        let c1 = b.create_block();
        b.brif(isobj, c1, &[], slow, &[]);
        b.switch_to_block(c1);
        let p = self.obj(b, ov);
        let hc = b.load(Type::I64, MemFlags::trusted(), p, 0);
        let rootp = self.import_data_b(b, "tsn2_dv_root");
        let root = b.load(Type::I64, MemFlags::trusted(), rootp, 0);
        let isdv = b.icmp(IntCC::Eq, hc, root);
        let c2 = b.create_block();
        b.brif(isdv, c2, &[], slow, &[]);
        b.switch_to_block(c2);
        // (len >= es && j <= len - es, unsigned)
        let len = b.load(Type::I64, MemFlags::trusted(), p, TA_LEN);
        let big = b.icmp_imm(IntCC::Uge, len, es);
        let room = b.iadd_imm(len, -es);
        let inb = b.icmp(IntCC::Ule, j, room);
        let ok = b.band(big, inb);
        let c3 = b.create_block();
        b.brif(ok, c3, &[], slow, &[]);
        b.switch_to_block(c3);
        let ab = b.load(Type::I64, MemFlags::trusted(), p, TA_AB);
        let abp = self.obj(b, ab);
        let base = b.load(Type::I64, MemFlags::trusted(), abp, AB_P);
        let off = b.load(Type::I64, MemFlags::trusted(), p, TA_OFF);
        let at = b.iadd(base, off);
        b.iadd(at, j)
    }
    fn isnum(&self, b: &mut FunctionBuilder, v: Value) -> Value {
        b.icmp_imm(IntCC::Ult, v, (0xFFF9u64 << 48) as i64)
    }
    /// a number's double (tsn2_tonum / tsn2_tonum_mix / tsn2p_tonum: `slow` for anything else)
    fn tonum_inline(&mut self, b: &mut FunctionBuilder, v: Value, slow: &str) -> R<Value> {
        if !inline_on() {
            return self.rt(b, slow, "v", 'd', &[v]);
        }
        let c = self.isnum(b, v);
        self.guarded(b, c, Type::F64, |_, b| Ok(b.unary(UnaryOp::Bitcast, Type::F64, v)), |l, b| l.rt(b, slow, "v", 'd', &[v]))
    }
    /// tsn2p_get_elem_at (rt/tsn2_elemfast.h): element `d` of an ordinary array, else to `slow`
    fn elem_at(&mut self, b: &mut FunctionBuilder, ov: Value, d: Value, slow: Block, join: Block) {
        let sh = b.iconst(Type::I64, 48);
        let top = b.ushr(ov, sh);
        let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
        let t1 = b.create_block();
        b.brif(isobj, t1, &[], slow, &[]);
        b.switch_to_block(t1);
        let p = self.obj(b, ov);
        let hc = b.load(Type::I64, MemFlags::trusted(), p, 0);
        let kind = b.load(Type::I16, MemFlags::trusted(), hc, HC_KIND);
        let isarr = b.icmp_imm(IntCC::Eq, kind, 2);
        let i = b.unary(UnaryOp::FToSSat, Type::I64, d);
        let back = b.unary(UnaryOp::SToF, Type::F64, i);
        let exact = b.fcmp(FloatCC::Eq, back, d);
        if inline_on() {
            // a typed array's element (tsn2p_get_elemn: the common element kinds; tsn2_canon for a float)
            let (arr, ta) = (b.create_block(), b.create_block());
            b.brif(isarr, arr, &[], ta, &[]);
            b.switch_to_block(ta);
            let isb = b.icmp_imm(IntCC::Eq, kind, TA_K_BYTES);
            let len = b.load(Type::I64, MemFlags::trusted(), p, TA_LEN);
            let inb = b.icmp(IntCC::Ult, i, len);
            let c = b.band(isb, exact);
            let c = b.band(c, inb);
            let t1 = b.create_block();
            b.brif(c, t1, &[], slow, &[]);
            b.switch_to_block(t1);
            let ab = b.load(Type::I64, MemFlags::trusted(), p, TA_AB);
            let abp = self.obj(b, ab);
            let base = b.load(Type::I64, MemFlags::trusted(), abp, AB_P);
            let off = b.load(Type::I64, MemFlags::trusted(), p, TA_OFF);
            let base = b.iadd(base, off);
            let ek = b.load(Type::I32, MemFlags::trusted(), p, TA_EK);
            for k in [TA_EK_U8, TA_EK_I32, TA_EK_U32, TA_EK_U16, TA_EK_I16, TA_EK_I8, TA_EK_F64, TA_EK_F32, TA_EK_U8C] {
                let (hit, next) = (b.create_block(), b.create_block());
                let is = b.icmp_imm(IntCC::Eq, ek, k as i64);
                b.brif(is, hit, &[], next, &[]);
                b.switch_to_block(hit);
                let sz = ta_size(k);
                let ko = if sz == 1 { i } else { b.imul_imm(i, sz) };
                let a = b.iadd(base, ko);
                let x = ta_load_f64(b, a, k);
                let v = b.unary(UnaryOp::Bitcast, Type::I64, x);
                b.jump(join, &[v]);
                b.switch_to_block(next);
            }
            b.jump(slow, &[]);
            b.switch_to_block(arr);
        }
        let len = b.load(Type::I32, MemFlags::trusted(), p, ARR_LEN);
        let len = b.unary(UnaryOp::Uext, Type::I64, len);
        let inb = b.icmp(IntCC::Ult, i, len);
        let c = b.band(isarr, exact);
        let c = b.band(c, inb);
        let t2 = b.create_block();
        b.brif(c, t2, &[], slow, &[]);
        b.switch_to_block(t2);
        let el = b.load(Type::I64, MemFlags::trusted(), p, ARR_EL);
        let s3 = b.iconst(Type::I64, 3);
        let off = b.ishl(i, s3);
        let at = b.iadd(el, off);
        let v = b.load(Type::I64, MemFlags::trusted(), at, 0);
        let hole = b.icmp_imm(IntCC::Eq, v, HOLE);
        b.brif(hole, slow, &[], join, &[v]);
    }
    /// tsn2p_get_elema / tsn2p_get_elemv inline (`num`: the key is known a number)
    fn get_elem_inline(&mut self, b: &mut FunctionBuilder, ov: Value, kv: Value, num: bool) -> R<Value> {
        let join = b.create_block();
        let r = b.append_block_param(join, Type::I64);
        let slow = b.create_block();
        if !num {
            let c = self.isnum(b, kv);
            let t = b.create_block();
            b.brif(c, t, &[], slow, &[]);
            b.switch_to_block(t);
        }
        let d = b.unary(UnaryOp::Bitcast, Type::F64, kv);
        self.elem_at(b, ov, d, slow, join);
        b.switch_to_block(slow);
        let v = if num { self.rt(b, "tsn2p_get_elemn", "vv", 'v', &[ov, kv])? } else { self.rt(b, "tsn2_get_elem", "vv", 'v', &[ov, kv])? };
        b.jump(join, &[v]);
        b.switch_to_block(join);
        Ok(r)
    }
    fn i2d(&self, b: &mut FunctionBuilder, x: Value) -> Value {
        b.unary(UnaryOp::SToF, Type::F64, x)
    }
    fn word(&mut self, b: &mut FunctionBuilder, d: u64) -> Value {
        self.words.insert(d);
        let a = self.glue_addr(b, &format!("fxw_{d:016x}"), 0);
        // (the fxw_ word is itself hidden and needs no alias: glue_tail skips names starting fxw_)
        b.load(Type::I32, MemFlags::trusted(), a, 0)
    }
    fn loc(&mut self, b: &mut FunctionBuilder, off: u32) -> Option<Value> {
        let k = self.f.locs.iter().position(|l| l.off == off)?;
        let p = format!("P_{:016x}", self.f.id.0);
        Some(self.glue_addr(b, &p, PT_D + k as i32))
    }

    fn inst(&mut self, b: &mut FunctionBuilder, i: &super::super::lir::LInst) -> R<Value> {
        use BinOp::*;
        let f = self.f;
        Ok(match &i.op {
            LOp::ConstF64(n) => b.f64const(*n),
            LOp::ConstBool(x) => b.iconst(Type::I8, *x as i64),
            LOp::ConstUndef => b.iconst(Type::I64, UNDEF),
            LOp::ConstNull => b.iconst(Type::I64, NULL),
            LOp::ConstStr(k) => {
                if let Some(d) = self.strs.list[*k as usize].strip_prefix(super::BIGINT_MARK) {
                    // (emit_c_consts.rs `defs`: the value made on first use, kept in bv<k>)
                    let d = d.to_string();
                    let n = kname(&self.strs.list[*k as usize]);
                    let bv = self.glue_addr(b, &format!("bv{}", &n[1..]), 0);
                    let v = b.load(Type::I64, MemFlags::trusted(), bv, 0);
                    let (make, join) = (b.create_block(), b.create_block());
                    b.set_cold(make);
                    let r = b.append_block_param(join, Type::I64);
                    let z = b.icmp_imm(IntCC::Eq, v, 0);
                    b.brif(z, make, &[], join, &[v]);
                    b.switch_to_block(make);
                    let cp = self.cstr(b, &d);
                    let len = b.iconst(Type::I64, d.len() as i64);
                    let m = self.rt(b, "tsn2_big_lit", "pv", 'v', &[cp, len])?;
                    b.store(MemFlags::trusted(), m, bv, 0);
                    b.jump(join, &[m]);
                    b.switch_to_block(join);
                    return Ok(r);
                }
                let p = self.key(b, *k);
                let t = b.iconst(Type::I64, STR_TAG);
                b.bor(p, t)
            }
            LOp::Param(k) => self.params[3 + *k as usize],
            LOp::This => self.params[1],
            LOp::NewTarget => self.params[2],
            LOp::EnvVal(k) | LOp::EnvCell(k) => b.load(Type::I64, MemFlags::trusted(), self.params[0], 8 * *k as i32),
            LOp::BoxF64(a) => {
                let a = self.v(*a)?;
                b.unary(UnaryOp::Bitcast, Type::I64, a)
            }
            LOp::BoxBool(a) => {
                let a = self.v(*a)?;
                self.bool_v(b, a)
            }
            LOp::ToNumV(a) => {
                let a = self.v(*a)?;
                self.tonum_inline(b, a, "tsn2_tonum")?
            }
            LOp::ToNumMixV(a) => {
                let a = self.v(*a)?;
                self.tonum_inline(b, a, "tsn2_tonum_mix")?
            }
            LOp::BoolToF64(a) => {
                let a = self.v(*a)?;
                let w = b.unary(UnaryOp::Uext, Type::I32, a);
                self.i2d(b, w)
            }
            LOp::TruthyV(a) => {
                let a = self.v(*a)?;
                self.rt(b, "tsn2_truthy", "v", 'b', &[a])?
            }
            LOp::TruthyF64(a) => {
                let a = self.v(*a)?;
                let z = b.f64const(0.0);
                let ne = b.fcmp(FloatCC::Ne, a, z);
                let eq = b.fcmp(FloatCC::Eq, a, a);
                b.band(ne, eq)
            }
            LOp::F64Bin(op, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                match op {
                    Add => b.binary(BinaryOp::Fadd, x, y),
                    Sub => b.binary(BinaryOp::Fsub, x, y),
                    Mul => b.binary(BinaryOp::Fmul, x, y),
                    Div => b.binary(BinaryOp::Fdiv, x, y),
                    Mod => self.rt(b, "tsn2p_fmod", "dd", 'd', &[x, y])?,
                    Exp => self.rt(b, "tsn2_pow", "dd", 'd', &[x, y])?,
                    BitAnd | BitOr | BitXor | Shl | Shr | UShr => {
                        let (p, q) = (self.toi32(b, x)?, self.toi32(b, y)?);
                        let r = match op {
                            BitAnd => b.band(p, q),
                            BitOr => b.bor(p, q),
                            BitXor => b.bxor(p, q),
                            _ => {
                                let s = b.band_imm(q, 31);
                                match op {
                                    Shl => b.ishl(p, s),
                                    Shr => b.sshr(p, s),
                                    _ => {
                                        let u = b.ushr(p, s);
                                        let w = b.unary(UnaryOp::Uext, Type::I64, u);
                                        return Ok(self.i2d(b, w));
                                    }
                                }
                            }
                        };
                        self.i2d(b, r)
                    }
                    _ => return no("f64bin op"),
                }
            }
            LOp::F64Cmp(op, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                let cc = match op {
                    Lt => FloatCC::Lt,
                    Le => FloatCC::Le,
                    Gt => FloatCC::Gt,
                    Ge => FloatCC::Ge,
                    StrictEq | LooseEq => FloatCC::Eq,
                    StrictNe | LooseNe => FloatCC::Ne,
                    _ => return no("f64cmp op"),
                };
                b.fcmp(cc, x, y)
            }
            LOp::F64Neg(a) => {
                let a = self.v(*a)?;
                b.unary(UnaryOp::Fneg, Type::F64, a)
            }
            LOp::F64BitNot(a) => {
                let a = self.v(*a)?;
                let p = self.toi32(b, a)?;
                let n = b.unary(UnaryOp::Bnot, Type::I32, p);
                self.i2d(b, n)
            }
            LOp::BoolNot(a) => {
                let a = self.v(*a)?;
                let one = b.iconst(Type::I8, 1);
                b.bxor(a, one)
            }
            LOp::BoolEq(eq, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                b.icmp(if *eq { IntCC::Eq } else { IntCC::Ne }, x, y)
            }
            LOp::VAdd(x, y) => match super::mixed(&self.fr, *x, *y) {
                Some((d, o, swap)) => {
                    let (d, o) = (self.v(d)?, self.v(o)?);
                    if inline_on() {
                        // (tsn2_add_vd / tsn2_add_dv: a number operand adds as doubles; the sum boxes without a test)
                        let c = self.isnum(b, o);
                        self.guarded(
                            b,
                            c,
                            Type::I64,
                            |_, b| {
                                let od = b.unary(UnaryOp::Bitcast, Type::F64, o);
                                let s = if swap { b.binary(BinaryOp::Fadd, od, d) } else { b.binary(BinaryOp::Fadd, d, od) };
                                Ok(b.unary(UnaryOp::Bitcast, Type::I64, s))
                            },
                            |l, b| if swap { l.rt(b, "tsn2_add_vd", "vd", 'v', &[o, d]) } else { l.rt(b, "tsn2_add_dv", "dv", 'v', &[d, o]) },
                        )?
                    } else if swap {
                        self.rt(b, "tsn2_add_vd", "vd", 'v', &[o, d])?
                    } else {
                        self.rt(b, "tsn2_add_dv", "dv", 'v', &[d, o])?
                    }
                }
                None => {
                    let (x, y) = (self.v(*x)?, self.v(*y)?);
                    self.rt(b, "tsn2_add", "vv", 'v', &[x, y])?
                }
            },
            LOp::VCmp(op, x, y) => self.vcmp(b, *op, *x, *y)?,
            LOp::VToStr(a) => {
                let a = self.v(*a)?;
                self.rt(b, "tsn2_tostr", "v", 'v', &[a])?
            }
            LOp::VTypeof(a) => {
                let a = self.v(*a)?;
                self.rt(b, "tsn2_typeof", "v", 'v', &[a])?
            }
            LOp::VIsNullish(a) => {
                let a = self.v(*a)?;
                self.rt(b, "tsn2_nullish", "v", 'b', &[a])?
            }
            LOp::VRel(op, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                match op {
                    InstanceOf => self.rt(b, "tsn2_instanceof", "vv", letter(self.ty(i.dst)), &[x, y])?,
                    // (in a loop: the key cache of the site, emit_c.rs hkc_)
                    In if self.hot || (f.loop_callee && !self.once) => {
                        let c = self.glue_addr(b, &format!("hkc_{:016x}_{}", f.id.0, i.dst), 0);
                        let r = self.rt(b, "tsn2p_has_kc", "vvp", 'b', &[y, x, c])?;
                        if self.ty(i.dst) == LTy::Bool { r } else { self.bool_v(b, r) }
                    }
                    In => self.rt(b, "tsn2_has", "vv", letter(self.ty(i.dst)), &[y, x])?,
                    _ => return no("vrel op"),
                }
            }
            LOp::LoadMod(d) => {
                let t = self.ty(i.dst);
                let a = self.glue_addr(b, &gname(*d), 0);
                b.load(ir_ty(t), MemFlags::trusted(), a, 0)
            }
            LOp::StoreMod(d, x) => {
                let a = self.glue_addr(b, &gname(*d), 0);
                let x = self.v(*x)?;
                b.store(MemFlags::trusted(), x, a, 0);
                self.undef(b)
            }
            LOp::CallDirect(d, args) => {
                let ptys: Vec<LTy> = args.iter().map(|a| self.ty(*a)).collect();
                let sig = self.fn_sig(&ptys, self.ty(i.dst));
                let mut av = vec![b.iconst(Type::I64, 0), b.iconst(Type::I64, UNDEF), b.iconst(Type::I64, UNDEF)];
                for a in args {
                    av.push(self.v(*a)?);
                }
                // a C function of the glue, or a Forge one (merged)
                let name = fname(*d);
                self.refs.insert(name.clone());
                self.call(b, &name, sig, &av).unwrap()
            }
            LOp::ConsoleLog(xs) => {
                let n = b.iconst(Type::I32, xs.len() as i64);
                let a = if xs.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, xs)? };
                self.rt(b, "tsn2_console_log", "ip", '_', &[n, a])?
            }
            LOp::Rt(name, args) => {
                if super::super::lir_big::takes_buf(name) {
                    // a BigInt temporary: the result's digits in a frame buffer of this instruction (emit_c.rs
                    // TSN2_BIGT_DECL, rt/tsn2_big.h: 2 * TSN2_BIGT uint32_t); its address escapes, so Forge keeps the slot
                    // live from here on
                    if self.gs.is_some() || args.len() != 2 || args.iter().any(|&a| self.ty(a) != LTy::V) || f.tys[i.dst as usize] != LTy::V {
                        return no("bigint buf");
                    }
                    let slot = b.func.create_stack_slot(8 * 17, 8);
                    let buf = b.stack_addr(slot, 0);
                    let (x, y) = (self.v(args[0])?, self.v(args[1])?);
                    return self.rt(b, name, "vvp", 'v', &[x, y, buf]);
                }
                if *name == "tsn2v_ro_mark" {
                    // (rt/tsn2_obj.h: a mark for TSN2_VERIFY builds only, `--check`; those are not Forge's)
                    return Ok(self.undef(b));
                }
                if *name == "tsn2p_init_run" {
                    // ({ static TsnInitC2 *ir_; tsn2p_init_run_o(&ir_, (const TsnV[]){args}, (n - 2) / 2) }) (rt/tsn2_priv.h)
                    let d = self.m.declare_data(&format!("fxir_{:016x}_{}", f.id.0, i.dst), Linkage::Local, DataKind::Zeroed);
                    self.m.decls.define_data(d, 8, vec![0; 8], vec![]);
                    let cp = b.symbol_addr(Symbol::Data(d), 0);
                    let a = self.argv(b, args)?;
                    let n = b.iconst(Type::I32, ((args.len().max(2) - 2) / 2) as i64);
                    return self.rt(b, "tsn2p_init_run_o", "ppi", 'v', &[cp, a, n]);
                }
                let dt = f.tys[i.dst as usize];
                if inline_on() && (dt == LTy::V || (dt == LTy::F64 && *name == "tsn2_ushr_v")) && args.iter().all(|&a| self.ty(a) == LTy::V) && num_op(name, args.len()) {
                    // a generic operator on numbers (emit_c_fast.rs rt_num): the double result inline, the runtime's for
                    // anything else (a BigInt, an object's valueOf)
                    let xs: Vec<Value> = args.iter().map(|&a| self.v(a)).collect::<R<_>>()?;
                    let mut c = self.isnum(b, xs[0]);
                    for &x in &xs[1..] {
                        let d = self.isnum(b, x);
                        c = b.band(c, d);
                    }
                    let name = *name;
                    return self.guarded(
                        b,
                        c,
                        if dt == LTy::V { Type::I64 } else { Type::F64 },
                        |l, b| {
                            let ds: Vec<Value> = xs.iter().map(|&x| b.unary(UnaryOp::Bitcast, Type::F64, x)).collect();
                            let r = l.num_op_inline(b, name, &ds)?;
                            Ok(if dt == LTy::V { b.unary(UnaryOp::Bitcast, Type::I64, r) } else { r })
                        },
                        |l, b| l.typed_call(b, name, args, i.dst),
                    );
                }
                if rt_sym(name).is_none() && !LIBM.contains(name) {
                    // (not in the runtime archive: another library's, icu / openssl / wasm; the C names it)
                    return self.thunk_lop(b, i).map_err(|_| format!("rt:{name}"));
                }
                self.typed_call(b, name, args, i.dst)?
            }
            LOp::Native(name, args) => {
                if let Some(id) = name.strip_prefix(crate::inline::FNIS).or_else(|| name.strip_prefix(crate::mir_yieldstar::GENIS).filter(|_| args.len() == 1)) {
                    // tsn2_bool(tsn2p_isfnc(f, e_<id>) [&& …]): the guards of inline.rs / mir_yieldstar.rs
                    let fv = self.v(args[0])?;
                    let e = self.glue_addr(b, &format!("e_{id}"), 0);
                    let (mut t, _) = self.isfnc(b, fv, e)?;
                    if name.starts_with(crate::inline::FNIS) && args.len() == 2 {
                        let a1 = self.v(args[1])?;
                        let u = self.rt(b, "tsn2_arr_species_plain_c", "v", 'b', &[a1])?;
                        t = b.band(t, u);
                    } else if name.starts_with(crate::mir_yieldstar::GENIS) {
                        let u = self.rt(b, "tsn2_gen_proto_plain", "", 'b', &[])?;
                        t = b.band(t, u);
                    } else if args.len() != 1 {
                        return no("native fnis");
                    }
                    let tb = self.bool_v(b, t);
                    return Ok(tb);
                }
                if name.starts_with(crate::mir_yieldstar::GENIS) && args.is_empty() {
                    let t = self.rt(b, "tsn2_gen_proto_plain", "", 'b', &[])?;
                    return Ok(self.bool_v(b, t));
                }
                if name == "__tsn2_dv_get" && args.len() == 4 && super::dv_inline() {
                    return self.typed_call(b, "tsn2p_dv_get", args, i.dst);
                }
                if rt_sym(name).is_none() && !LIBM.contains(&name.as_str()) {
                    return self.thunk_lop(b, i).map_err(|_| format!("rt:{name}"));
                }
                self.typed_call(b, name, args, i.dst)?
            }
            LOp::NewCell(x) => {
                let x = self.v(*x)?;
                self.rt(b, "tsn2_cell", "v", 'p', &[x])?
            }
            LOp::LoadCell(c) => {
                let c = self.v(*c)?;
                b.load(Type::I64, MemFlags::trusted(), c, 0)
            }
            LOp::StoreCell(c, x) => {
                let (cv, xv) = (self.v(*c)?, self.v(*x)?);
                b.store(MemFlags::trusted(), xv, cv, 0);
                if self.fr.needs_wb(*x) {
                    self.rt(b, "tsn2_wb", "p", '_', &[cv])?;
                }
                self.undef(b)
            }
            LOp::MakeClosure(d, cells) => {
                let code = self.glue_addr(b, &format!("e_{:016x}", d.0), 0);
                let cta = self.glue_addr(b, &format!("ct_{:016x}", d.0), 0);
                let ct = b.load(Type::I64, MemFlags::trusted(), cta, 0);
                let w = self.word(b, d.0);
                let nm = self.glue_addr(b, &nmname(*d), 0);
                let n = b.iconst(Type::I32, cells.len() as i64);
                let cv = if cells.is_empty() {
                    b.iconst(Type::I64, 0)
                } else {
                    let base = b.stack_addr(self.cells.unwrap(), 0);
                    for (k, c) in cells.iter().enumerate() {
                        let v = self.v(*c)?;
                        b.store(MemFlags::trusted(), v, base, 8 * k as i32);
                    }
                    base
                };
                let r = self.rt(b, "tsn2_closure_u", "ppipip", 'v', &[code, ct, w, nm, n, cv])?;
                let vm = cells.iter().enumerate().filter(|(k, c)| *k < 32 && f.tys[**c as usize] == LTy::V).fold(0u32, |m, (k, _)| m | 1 << k);
                if vm != 0 {
                    let m = b.iconst(Type::I32, vm as i64);
                    self.rt(b, "tsn2_fn_vmask", "vi", 'v', &[r, m])?
                } else {
                    r
                }
            }
            LOp::FuncObj(d) => {
                let slot = self.glue_addr(b, &format!("fo_{:016x}", d.0), 0);
                let code = self.glue_addr(b, &format!("e_{:016x}", d.0), 0);
                let cta = self.glue_addr(b, &format!("ct_{:016x}", d.0), 0);
                let ct = b.load(Type::I64, MemFlags::trusted(), cta, 0);
                let w = self.word(b, d.0);
                let nm = self.glue_addr(b, &nmname(*d), 0);
                self.rt(b, "tsn2_funcobj", "pppip", 'v', &[slot, code, ct, w, nm])?
            }
            LOp::Call(fv, t, args) => {
                let (fv, t) = (self.v(*fv)?, self.v(*t)?);
                let n = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                self.rt(b, "tsn2_call", "vvip", 'v', &[fv, t, n, a])?
            }
            LOp::Construct(fv, args, nt, text) => {
                let (fv, ntv) = (self.v(*fv)?, self.v(*nt)?);
                let n = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                let k = self.key(b, *text);
                let sited = !self.strs.list.get(*text as usize).is_some_and(|t| t == "Super constructor");
                let loc = if sited { self.loc(b, i.src) } else { None };
                // TSN2_NEW_SITE: the place a constructed Error captures, saved and restored around the construct
                let nl = match loc {
                    Some(l) => {
                        let g = self.import_data_b(b, "tsn2_new_loc");
                        let old = b.load(Type::I64, MemFlags::trusted(), g, 0);
                        b.store(MemFlags::trusted(), l, g, 0);
                        Some((g, old))
                    }
                    None if sited => {
                        let g = self.import_data_b(b, "tsn2_new_loc");
                        let old = b.load(Type::I64, MemFlags::trusted(), g, 0);
                        let z = b.iconst(Type::I64, 0);
                        b.store(MemFlags::trusted(), z, g, 0);
                        Some((g, old))
                    }
                    None => None,
                };
                let r = self.rt(b, "tsn2_construct", "vipvp", 'v', &[fv, n, a, ntv, k])?;
                if let Some((g, old)) = nl {
                    b.store(MemFlags::trusted(), old, g, 0);
                }
                r
            }
            LOp::NewArr(vs) => match vs.len() {
                0 => self.rt(b, "tsn2_new_arr0", "", 'v', &[])?,
                1 => {
                    let x = self.v(vs[0])?;
                    self.rt(b, "tsn2_new_arr1", "v", 'v', &[x])?
                }
                2 => {
                    let (x, y) = (self.v(vs[0])?, self.v(vs[1])?);
                    self.rt(b, "tsn2_new_arr2", "vv", 'v', &[x, y])?
                }
                _ => {
                    let n = b.iconst(Type::I32, vs.len() as i64);
                    let a = self.argv(b, vs)?;
                    self.rt(b, "tsn2_new_arr", "ip", 'v', &[n, a])?
                }
            },
            LOp::NewObj(n, ks, vs) => {
                let lit = self.ic(b, "lit", *n);
                if ks.is_empty() {
                    self.rt(b, "tsn2_new_obj0", "p", 'v', &[lit])?
                } else {
                    // the key array: a stack copy of the interned key pointers after the values
                    let a = self.argv(b, vs)?;
                    let kslot = b.func.create_stack_slot(8 * ks.len() as u32, 8);
                    let kb = b.stack_addr(kslot, 0);
                    for (j, k) in ks.iter().enumerate() {
                        let kp = self.key(b, *k);
                        b.store(MemFlags::trusted(), kp, kb, 8 * j as i32);
                    }
                    let c = b.iconst(Type::I32, ks.len() as i64);
                    self.rt(b, "tsn2_new_obj", "pipp", 'v', &[lit, c, kb, a])?
                }
            }
            LOp::GetIC(n, o, k) => {
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                let nm = if self.strs.list[*k as usize] == "length" { if super::dual() && super::dualk() != 2 { "tsn2p_getlen2" } else { "tsn2_getlen" } } else { "tsn2_get" };
                self.rt(b, nm, "vpp", 'v', &[ov, kp, ic])?
            }
            LOp::SetIC(n, o, k, x) => {
                let (ov, xv) = (self.v(*o)?, self.v(*x)?);
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                let nm = if self.fr.needs_wb(*x) { "tsn2_set_wb" } else if self.fr.boxed[*x as usize] { "tsn2_setn" } else { "tsn2_set" };
                self.rt(b, nm, "vpvp", '_', &[ov, kp, xv, ic])?;
                self.undef(b)
            }
            LOp::GlobalIC(n, k) => {
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                self.rt(b, "tsn2_global_get", "pp", 'v', &[kp, ic])?
            }
            // (keyed by a module variable's value: its site cache, emit_c.rs `inst_c`)
            LOp::GetElemV(o, k) if !super::ckeys() && self.fr.modkey[*k as usize] && self.ty(*o) == LTy::V && self.ty(*k) == LTy::V => {
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                let c = self.glue_addr(b, &super::modkey_pic(f, *k), 0);
                self.rt(b, super::get_elem_s(), "vvp", 'v', &[ov, kv, c])?
            }
            LOp::GetElemV(o, k) => {
                if super::ckeys() || self.fr.modkey[*k as usize] {
                    return self.thunk_lop(b, i);
                }
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                if inline_on() && !(super::dual() && super::dualk() != 1) {
                    return self.get_elem_inline(b, ov, kv, self.fr.boxed[*k as usize]);
                }
                let nm = format!("tsn2p_get_elem{}{}", if self.fr.boxed[*k as usize] { "a" } else { "v" }, if super::dual() && super::dualk() != 1 { "2" } else { "" });
                self.rt(b, &nm, "vv", 'v', &[ov, kv])?
            }
            LOp::SetElemV(o, k, x) if !self.fr.boxed[*k as usize] && (self.hot || self.once) => {
                // emit_c.rs inst_c: in a loop the site's kind cache (skc_), in a run-once function the generic write
                let (ov, kv, xv) = (self.v(*o)?, self.v(*k)?, self.v(*x)?);
                if self.hot {
                    let c = self.glue_addr(b, &format!("skc_{:016x}_{}", f.id.0, i.dst), 0);
                    self.rt(b, "tsn2p_set_elemv_k", "vvvp", '_', &[ov, kv, xv, c])?;
                } else {
                    let nm = if self.fr.needs_wb(*x) { "tsn2_set_elem_wb" } else { "tsn2_set_elem" };
                    self.rt(b, nm, "vvv", '_', &[ov, kv, xv])?;
                }
                self.undef(b)
            }
            LOp::SetElemV(o, k, x) => {
                let (ov, kv, xv) = (self.v(*o)?, self.v(*k)?, self.v(*x)?);
                let fast = format!("tsn2p_set_elem{}", if self.fr.boxed[*k as usize] { "a" } else { "v" });
                let ok = self.rt(b, &fast, "vvv", 'b', &[ov, kv, xv])?;
                let slow = b.create_block();
                let join = b.create_block();
                b.brif(ok, join, &[], slow, &[]);
                b.switch_to_block(slow);
                let nm = if self.fr.needs_wb(*x) { "tsn2_set_elem_wb" } else { "tsn2_set_elem" };
                self.rt(b, nm, "vvv", '_', &[ov, kv, xv])?;
                b.jump(join, &[]);
                b.switch_to_block(join);
                self.undef(b)
            }
            LOp::CallMethodIC(n, o, k, args) => {
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                let c = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                self.rt(b, "tsn2_call_method", "vppip", 'v', &[ov, kp, ic, c, a])?
            }
            LOp::CallMethodElem(o, k, args) => {
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                let c = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                self.rt(b, "tsn2_call_method_elem", "vvip", 'v', &[ov, kv, c, a])?
            }
            LOp::CatchValue => self.rt(b, "tsn2_catch", "", 'v', &[])?,
            LOp::RegExpLit(n, src, fl, once) => {
                // tsn2_regexp_lit(&rl<site>, k_<source>, "<flags>") (emit_c.rs): the site's cache in the glue, the flags a C string
                let site = self.glue_addr(b, &format!("rl{}_{n}", &fname(self.f.id)[2..]), 0);
                let k = self.key(b, *src);
                let flags = self.strs.list[*fl as usize].clone();
                let fp = self.cstr(b, &flags);
                self.rt(b, if *once { "tsn2_regexp_lit1" } else { "tsn2_regexp_lit" }, "ppp", 'v', &[site, k, fp])?
            }
            LOp::EvalMods(_) => self.thunk_lop(b, i)?,
            LOp::ResumeKind => {
                let rk = self.gs.as_ref().ok_or("resume kind outside a resumable body")?.rk;
                b.unary(UnaryOp::SToF, Type::F64, rk)
            }
            LOp::ResumeVal => self.gs.as_ref().ok_or("resume value outside a resumable body")?.rv,
            // yield* (emit_c_exc.rs: the delegate's iterator, one step of it)
            LOp::DelegateIter(v) => {
                let x = self.v(*v)?;
                let ag = b.iconst(Type::I32, matches!(self.f.gk, crate::hir::GenKind::AsyncGen) as i64);
                self.rt(b, "tsn2_deleg_iter", "vi", 'v', &[x, ag])?
            }
            LOp::DelegateStep(it, k, v) => {
                let (itv, kv, vv) = (self.v(*it)?, self.v(*k)?, self.v(*v)?);
                let name = if matches!(self.f.gk, crate::hir::GenKind::AsyncGen) { "tsn2_deleg_step" } else { "tsn2_deleg_step_s" };
                self.rt(b, name, "vdv", 'v', &[itv, kv, vv])?
            }
            LOp::Opt(o) => self.opt(b, o, i.dst)?,
        })
    }

    /// the object pointer of a tagged object value (tsn2_o)
    fn obj(&self, b: &mut FunctionBuilder, v: Value) -> Value {
        b.band_imm(v, 0x0000_FFFF_FFFF_FFFF)
    }

    /// a C string constant (NUL-terminated, private to the object)
    fn cstr(&mut self, b: &mut FunctionBuilder, t: &str) -> Value {
        let mut bytes = t.as_bytes().to_vec();
        bytes.push(0);
        let d = self.m.decls.anon_data(DataKind::ReadOnly, 1, bytes, vec![]);
        b.symbol_addr(Symbol::Data(d), 0)
    }
    /// a shape's hidden class (`hcl_<h>`: the cached pointer, else made from its descriptor, emit_c_consts.rs)
    fn shape_hc(&mut self, b: &mut FunctionBuilder, cname: &str) -> R<Value> {
        let va = self.glue_addr(b, &format!("v{cname}"), 0);
        let h = b.load(Type::I64, MemFlags::trusted(), va, 0);
        let (mk, join) = (b.create_block(), b.create_block());
        let r = b.append_block_param(join, Type::I64);
        b.set_cold(mk);
        let null = b.icmp_imm(IntCC::Eq, h, 0);
        b.brif(null, mk, &[], join, &[h]);
        b.switch_to_block(mk);
        let sd = self.glue_addr(b, &format!("sd{cname}"), 0);
        let x = self.rt(b, "tsn2p_shape_hcd", "p", 'p', &[sd])?;
        b.jump(join, &[x]);
        b.switch_to_block(join);
        Ok(r)
    }
    /// branch to `hit` when `ov` is an object whose class is the glue's `*cls` (else `slow`); the object pointer
    fn is_class(&mut self, b: &mut FunctionBuilder, ov: Value, cls: &str, hit: Block, slow: Block) -> Value {
        let p = self.obj(b, ov);
        let s48 = b_i64(b, 48);
        let top = b.ushr(ov, s48);
        let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
        let chk = b.create_block();
        b.brif(isobj, chk, &[], slow, &[]);
        b.switch_to_block(chk);
        let h = b.load(Type::I64, MemFlags::trusted(), p, 0);
        let ca = self.glue_addr(b, cls, 0);
        let c = b.load(Type::I64, MemFlags::trusted(), ca, 0);
        let eq = b.icmp(IntCC::Eq, h, c);
        b.brif(eq, hit, &[], slow, &[]);
        p
    }
    /// a kinded slot written with `x`: unless it is a number, `name(args)` (rt/tsn2_kind.h)
    fn kinded(&mut self, b: &mut FunctionBuilder, x: Value, name: &str, ps: &str, args: &[Value]) -> R<()> {
        let isn = b.icmp_imm(IntCC::Ult, x, (0xFFF9u64 << 48) as i64);
        let (other, join) = (b.create_block(), b.create_block());
        b.brif(isn, join, &[], other, &[]);
        b.switch_to_block(other);
        self.rt(b, name, ps, '_', args)?;
        b.jump(join, &[]);
        b.switch_to_block(join);
        Ok(())
    }
    /// the card barrier after storing `x` at p + off (TSN2_STORE_SLOT: when x is a heap pointer)
    fn barrier(&mut self, b: &mut FunctionBuilder, p: Value, off: i32, x: Value) -> R<()> {
        let h = b.icmp_imm(IntCC::Uge, x, (0xFFFAu64 << 48) as i64);
        let (wb, join) = (b.create_block(), b.create_block());
        b.brif(h, wb, &[], join, &[]);
        b.switch_to_block(wb);
        let slot = b.iadd_imm(p, off as i64);
        self.rt(b, "tsn2_wb", "p", '_', &[slot])?;
        b.jump(join, &[]);
        b.switch_to_block(join);
        Ok(())
    }
    /// a result in a representation, boxed as a value (lir_opt.rs `boxed`)
    fn box_as(&mut self, b: &mut FunctionBuilder, t: LTy, x: Value) -> R<Value> {
        Ok(match t {
            LTy::V => x,
            LTy::F64 => b.unary(UnaryOp::Bitcast, Type::I64, x),
            LTy::Bool => self.bool_v(b, x),
            LTy::I32 | LTy::I64 => {
                let d = self.i2d(b, x);
                b.unary(UnaryOp::Bitcast, Type::I64, d)
            }
            LTy::Cell => return no("cell result"),
        })
    }
    /// method `fv` of `ov`: `d`'s direct entry when it is a closure of d (its result boxed), else [[Call]] of it with `va`
    #[allow(clippy::too_many_arguments)]
    fn method_direct(&mut self, b: &mut FunctionBuilder, fv: Value, ov: Value, kp: Value, d: super::super::hir::DeclId, args: &[LVal], va: &[LVal], ret: LTy) -> R<Value> {
        let e = self.glue_addr(b, &format!("e_{:016x}", d.0), 0);
        let (is, p) = self.isfnc(b, fv, e)?;
        let (yes, nob, join) = (b.create_block(), b.create_block(), b.create_block());
        let r = b.append_block_param(join, Type::I64);
        b.brif(is, yes, &[], nob, &[]);
        b.switch_to_block(yes);
        let p = p.unwrap_or_else(|| self.obj(b, fv));
        let env = b.iadd_imm(p, FN_ENV as i64);
        let mut av = vec![env, ov, b.iconst(Type::I64, UNDEF)];
        for a in args {
            av.push(self.v(*a)?);
        }
        let ptys: Vec<LTy> = args.iter().map(|a| self.ty(*a)).collect();
        let x = self.direct(b, d, &ptys, ret, &av);
        let x = self.box_as(b, ret, x)?;
        b.jump(join, &[x]);
        b.switch_to_block(nob);
        let c = b.iconst(Type::I32, va.len() as i64);
        let a = if va.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, va)? };
        let y = self.rt(b, "tsn2p_callmf", "vvpip", 'v', &[fv, ov, kp, c, a])?;
        b.jump(join, &[y]);
        b.switch_to_block(join);
        Ok(r)
    }

    /// Constant data private to the object: bytes, pointers at `relocs` (offset, symbol). Writable when it holds pointers (no
    /// text relocation in a position-independent executable; Mach-O wants pointer tables in a writable segment too).
    fn const_data(&mut self, bytes: Vec<u8>, relocs: Vec<(u32, Symbol)>, align: u32) -> forge_ir::DataId {
        let kind = if relocs.is_empty() { DataKind::ReadOnly } else { DataKind::Writable };
        let rs = relocs.into_iter().map(|(offset, target)| forge_ir::DataReloc { offset, target, addend: 0 }).collect();
        self.m.decls.anon_data(kind, align, bytes, rs)
    }
    fn cstr_data(&mut self, t: &str) -> forge_ir::DataId {
        let mut bytes = t.as_bytes().to_vec();
        bytes.push(0);
        self.const_data(bytes, vec![], 1)
    }
    /// an array of pointers (None: NULL)
    fn ptr_array(&mut self, xs: &[Option<Symbol>]) -> forge_ir::DataId {
        let relocs = xs.iter().enumerate().filter_map(|(i, x)| x.map(|s| (8 * i as u32, s))).collect();
        self.const_data(vec![0; 8 * xs.len()], relocs, 8)
    }

    /// The receiver-contract entry f_<id> (emit_c.rs `rcon_entry`): when every receiver passes its contract (rt/tsn2_contract.h
    /// TSN2_RCON_OK: the classes cached in a TsnRcon2, else tsn2_rcon_slow with the descriptor TsnCtr2), the clone runs, else
    /// the generic body r_<id> (`generic`). Returns the entry and its signature.
    fn rcon_entry(&mut self, r: &super::super::predict::rcon::Rcon, generic: FuncId) -> R<(FuncId, Signature)> {
        let f = self.f;
        let fsig = self.fn_sig(&f.ptys, f.rty);
        let esig = Signature::new(&[Type::I64, Type::I64, Type::I32, Type::I64], &[Type::I64]);
        // the checks' constant parts: per receiver a TsnCtr2 { name, on, nk, nm, wr, ks, ms, es } (56 bytes) and its cache
        let name = self.cstr_data(&f.name);
        let mut recv = Vec::new();
        for rv in &r.recv {
            let (mut ks, mut wr, mut pv) = (Vec::new(), String::new(), Vec::new());
            for (k, &w) in rv.keys.iter().zip(&rv.writes) {
                match k.strip_prefix('\u{1}') {
                    Some(e) => {
                        ks.push(None);
                        match e.parse::<u32>() {
                            Ok(e) => {
                                pv.push(e);
                                wr.push('c');
                            }
                            Err(_) => wr.push('u'),
                        }
                    }
                    None => {
                        let d = self.cstr_data(k);
                        ks.push(Some(Symbol::Data(d)));
                        wr.push(if w { 'w' } else { 'r' });
                    }
                }
            }
            let ms: Vec<Option<Symbol>> = rv.methods.iter().map(|(k, _)| Some(Symbol::Data(self.cstr_data(k)))).collect();
            let es: Vec<Option<Symbol>> = rv.methods.iter().map(|(_, d)| Some(Symbol::Func(self.import_fn(&format!("e_{:016x}", d.0), esig.clone())))).collect();
            let wrd = self.cstr_data(&wr);
            let mut bytes = vec![0u8; 56];
            bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
            bytes[12..16].copy_from_slice(&(ks.len() as u32).to_le_bytes());
            bytes[16..20].copy_from_slice(&(ms.len() as u32).to_le_bytes());
            let mut relocs = vec![(0, Symbol::Data(name)), (24, Symbol::Data(wrd))];
            if !ks.is_empty() {
                relocs.push((32, Symbol::Data(self.ptr_array(&ks))));
            }
            if !ms.is_empty() {
                relocs.push((40, Symbol::Data(self.ptr_array(&ms))));
                relocs.push((48, Symbol::Data(self.ptr_array(&es))));
            }
            let rd = self.const_data(bytes, relocs, 8);
            // TsnRcon2 { ok[2], bad, ep }: 32 zero bytes
            let rc = self.m.decls.anon_data(DataKind::Zeroed, 8, vec![0; 32], vec![]);
            recv.push((rv.at, rd, rc, pv));
        }
        let fid = self.m.declare_func(&fname(f.id), fsig.clone(), Linkage::Hidden);
        let mut func = Function::new(fname(f.id), fsig.clone());
        let npv = recv.iter().map(|x| x.3.len()).max().unwrap_or(0);
        let pvslot = (npv > 0).then(|| func.create_stack_slot(8 * npv as u32, 8));
        let mut ssa = SsaState::default();
        {
            let mut b = FunctionBuilder::new(&mut func, &mut ssa);
            let entry = b.create_block();
            b.switch_to_block(entry);
            let mut ps = vec![b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I64), b.append_block_param(entry, Type::I64)];
            for t in &f.ptys {
                ps.push(b.append_block_param(entry, ir_ty(*t)));
            }
            let rt: Vec<Type> = fsig.returns.iter().map(|r| r.ty).collect();
            let (clone, generic_b) = (b.create_block(), b.create_block());
            let mut next = b.create_block();
            let epa = self.import_data_b(&mut b, "tsn2_proto_epoch");
            if r.trusted {
                // (new.target TSN2_TRUE: a caller whose check covered this one)
                let t = b.icmp_imm(IntCC::Eq, ps[2], TRUE);
                b.brif(t, clone, &[], next, &[]);
            } else {
                b.jump(next, &[]);
            }
            for (k, (at, rd, rc, pv)) in recv.iter().enumerate() {
                b.switch_to_block(next);
                next = if k + 1 < recv.len() { b.create_block() } else { clone };
                let x = if *at == super::super::predict::rcon::THIS { ps[1] } else { ps[3 + *at as usize] };
                let rca = b.symbol_addr(Symbol::Data(*rc), 0);
                // tsn2_rcon_fast: an object whose class passed (ok[0], ok[1]) / failed (bad) at this prototype epoch
                let (obj, h1, h2, h3, slow) = (b.create_block(), b.create_block(), b.create_block(), b.create_block(), b.create_block());
                b.set_cold(slow);
                let sh = b.iconst(Type::I64, 48);
                let t = b.ushr(x, sh);
                let isobj = b.icmp_imm(IntCC::Eq, t, 0xFFFC);
                b.brif(isobj, obj, &[], slow, &[]);
                b.switch_to_block(obj);
                let ep = b.load(Type::I64, MemFlags::trusted(), rca, 24);
                let cur = b.load(Type::I64, MemFlags::trusted(), epa, 0);
                let same = b.icmp(IntCC::Eq, ep, cur);
                b.brif(same, h1, &[], slow, &[]);
                b.switch_to_block(h1);
                let p = self.obj(&mut b, x);
                let h = b.load(Type::I64, MemFlags::trusted(), p, 0);
                let ok0 = b.load(Type::I64, MemFlags::trusted(), rca, 0);
                let e0 = b.icmp(IntCC::Eq, h, ok0);
                b.brif(e0, next, &[], h2, &[]);
                b.switch_to_block(h2);
                let ok1 = b.load(Type::I64, MemFlags::trusted(), rca, 8);
                let e1 = b.icmp(IntCC::Eq, h, ok1);
                b.brif(e1, next, &[], h3, &[]);
                b.switch_to_block(h3);
                let bad = b.load(Type::I64, MemFlags::trusted(), rca, 16);
                let eb = b.icmp(IntCC::Eq, h, bad);
                b.brif(eb, generic_b, &[], slow, &[]);
                // tsn2_rcon_slow(t, c, d, pv): pv the private names' values (*env[e])
                b.switch_to_block(slow);
                let pva = match pvslot.filter(|_| !pv.is_empty()) {
                    Some(sl) => {
                        let base = b.stack_addr(sl, 0);
                        for (i, e) in pv.iter().enumerate() {
                            let cell = b.load(Type::I64, MemFlags::trusted(), ps[0], 8 * *e as i32);
                            let v = b.load(Type::I64, MemFlags::trusted(), cell, 0);
                            b.store(MemFlags::trusted(), v, base, 8 * i as i32);
                        }
                        base
                    }
                    None => b.iconst(Type::I64, 0),
                };
                let rda = b.symbol_addr(Symbol::Data(*rd), 0);
                let ok = self.rt(&mut b, "tsn2_rcon_slow", "vppp", 'b', &[x, rca, rda, pva])?;
                b.brif(ok, next, &[], generic_b, &[]);
            }
            if recv.is_empty() {
                b.switch_to_block(next);
                b.jump(clone, &[]);
            }
            b.switch_to_block(clone);
            let c = self.direct(&mut b, r.id, &f.ptys, f.rty, &ps);
            b.ret(&[c]);
            b.switch_to_block(generic_b);
            let call = b.call(generic, &ps, &rt);
            let g = b.func.first_result(call);
            b.ret(&[g]);
            b.seal_all_blocks();
            b.finalize();
        }
        self.m.define_func(fid, func);
        Ok((fid, fsig))
    }

    /// AGO hint entry (emit_c.rs `hint_entry`): when every hinted parameter has its hinted kind, the specialized clone runs
    /// (arguments unboxed, its result boxed), else the body (`body`). Without emit_c's hit/miss counters (TSN2_HINT_STATS).
    #[allow(clippy::too_many_arguments)]
    fn hint_entry(&mut self, b: &mut FunctionBuilder, clone: super::super::hir::DeclId, kinds: &[u8], ptys: &[LTy], rty: LTy, body: Block) -> R<()> {
        use super::super::predict::{P_BOOL, P_I32, P_NULL, P_NUM, P_STR, P_UNDEF};
        let f = self.f;
        // tsn2p_is_i32: an int32 value, not -0 (the saturating conversion makes the out-of-range ones differ)
        let is_i32 = |b: &mut FunctionBuilder, d: Value| {
            let i = b.unary(UnaryOp::FToSSat, Type::I32, d);
            let back = b.unary(UnaryOp::SToF, Type::F64, i);
            let eq = b.fcmp(FloatCC::Eq, d, back);
            let bits = b.unary(UnaryOp::Bitcast, Type::I64, d);
            let nz = b.icmp_imm(IntCC::Ne, bits, i64::MIN);
            b.band(eq, nz)
        };
        let mut cond: Option<Value> = None;
        let mut and = |b: &mut FunctionBuilder, c: Value| cond = Some(match cond { Some(x) => b.band(x, c), None => c });
        for (i, &k) in kinds.iter().enumerate() {
            let a = self.params[3 + i];
            if k == P_I32 {
                match f.ptys[i] {
                    LTy::V => {
                        // (a number first: a value that is not one is never read as a double)
                        let n = self.isnum(b, a);
                        let (chk, join) = (b.create_block(), b.create_block());
                        let r = b.append_block_param(join, Type::I8);
                        let no = b.iconst(Type::I8, 0);
                        b.brif(n, chk, &[], join, &[no]);
                        b.switch_to_block(chk);
                        let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                        let y = is_i32(b, d);
                        b.jump(join, &[y]);
                        b.switch_to_block(join);
                        and(b, r);
                    }
                    LTy::F64 => {
                        let y = is_i32(b, a);
                        and(b, y);
                    }
                    _ => {}
                }
                continue;
            }
            if k == 0 || f.ptys[i] != LTy::V {
                continue;
            }
            let mut alt: Option<Value> = None;
            let mut or = |b: &mut FunctionBuilder, c: Value| alt = Some(match alt { Some(x) => b.bor(x, c), None => c });
            if k & P_NUM != 0 {
                let c = self.isnum(b, a);
                or(b, c);
            }
            if k & P_BOOL != 0 {
                let x = b.icmp_imm(IntCC::Eq, a, TRUE);
                let y = b.icmp_imm(IntCC::Eq, a, FALSE);
                or(b, x);
                or(b, y);
            }
            if k & P_STR != 0 {
                let sh = b.iconst(Type::I64, 48);
                let t = b.ushr(a, sh);
                let c = b.icmp_imm(IntCC::Eq, t, 0xFFFB);
                or(b, c);
            }
            if k & P_UNDEF != 0 {
                let c = b.icmp_imm(IntCC::Eq, a, UNDEF);
                or(b, c);
            }
            if k & P_NULL != 0 {
                let c = b.icmp_imm(IntCC::Eq, a, NULL);
                or(b, c);
            }
            match alt {
                Some(c) => and(b, c),
                None => return no("hint kind"),
            }
        }
        let fast = b.create_block();
        match cond {
            Some(c) => b.brif(c, fast, &[], body, &[]),
            None => b.jump(fast, &[]),
        }
        b.switch_to_block(fast);
        let mut av = vec![self.params[0], self.params[1], self.params[2]];
        for (i, &t) in ptys.iter().enumerate() {
            let a = self.params[3 + i];
            av.push(match (f.ptys[i], t) {
                (x, y) if x == y => a,
                (LTy::V, LTy::F64) => b.unary(UnaryOp::Bitcast, Type::F64, a),
                (LTy::V, LTy::I32) => {
                    let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                    b.unary(UnaryOp::FToSSat, Type::I32, d)
                }
                (LTy::V, LTy::I64) => {
                    let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                    b.unary(UnaryOp::FToSSat, Type::I64, d)
                }
                (LTy::V, LTy::Bool) => b.icmp_imm(IntCC::Eq, a, TRUE),
                (from, to) => return no(format!("hint argument {from:?} -> {to:?}")),
            });
        }
        let r = self.direct(b, clone, ptys, rty, &av);
        let r = match (rty, f.rty) {
            (x, y) if x == y => r,
            (from, LTy::V) => self.box_as(b, from, r)?,
            (from, to) => return no(format!("hint result {from:?} -> {to:?}")),
        };
        b.ret(&[r]);
        Ok(())
    }

    /// a call of function `d`'s direct entry
    fn direct(&mut self, b: &mut FunctionBuilder, d: super::super::hir::DeclId, ptys: &[LTy], rty: LTy, av: &[Value]) -> Value {
        let sig = self.fn_sig(ptys, rty);
        let name = fname(d);
        self.refs.insert(name.clone());
        self.call(b, &name, sig, av).unwrap()
    }

    /// `name(args...)` returning `ret` (None: void, the value is undefined), arguments in their representations
    fn call_typed(&mut self, b: &mut FunctionBuilder, name: &str, args: &[LVal], ret: Option<LTy>) -> R<Value> {
        let ps: String = args.iter().map(|a| letter(self.ty(*a))).collect();
        let av = args.iter().map(|a| self.v(*a)).collect::<R<Vec<_>>>()?;
        self.rt(b, name, &ps, ret.map_or('_', letter), &av)
    }

    fn opt(&mut self, b: &mut FunctionBuilder, op: &super::super::lir_opt::OOp, dst: LVal) -> R<Value> {
        use super::super::lir_opt::OOp;
        use BinOp::*;
        let dty = self.ty(dst);
        Ok(match op {
            OOp::Unbox(t, a) => {
                let a = self.v(*a)?;
                match t {
                    LTy::F64 => b.unary(UnaryOp::Bitcast, Type::F64, a),
                    LTy::I32 | LTy::I64 => {
                        let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                        b.unary(UnaryOp::FToSSat, ir_ty(*t), d)
                    }
                    LTy::Bool => b.icmp_imm(IntCC::Eq, a, TRUE),
                    _ => return no("unbox ty"),
                }
            }
            OOp::Conv(from, to, a) => {
                let a = self.v(*a)?;
                match (from, to) {
                    (x, y) if x == y => a,
                    (LTy::Bool, LTy::I32 | LTy::I64) => b.unary(UnaryOp::Uext, ir_ty(*to), a),
                    (LTy::Bool, LTy::F64) => {
                        let w = b.unary(UnaryOp::Uext, Type::I32, a);
                        self.i2d(b, w)
                    }
                    (LTy::I32 | LTy::I64, LTy::Bool) => b.icmp_imm(IntCC::Ne, a, 0),
                    (LTy::F64, LTy::Bool) => {
                        let z = b.f64const(0.0);
                        let ne = b.fcmp(FloatCC::Ne, a, z);
                        let eq = b.fcmp(FloatCC::Eq, a, a);
                        b.band(ne, eq)
                    }
                    (LTy::I32, LTy::I64) => b.unary(UnaryOp::Sext, Type::I64, a),
                    (LTy::I64, LTy::I32) => b.unary(UnaryOp::Trunc, Type::I32, a),
                    (LTy::I32 | LTy::I64, LTy::F64) => self.i2d(b, a),
                    (LTy::F64, LTy::I32 | LTy::I64) => b.unary(UnaryOp::FToSSat, ir_ty(*to), a),
                    _ => return no("conv"),
                }
            }
            OOp::IntBin(op, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                match op {
                    Add => b.iadd(x, y),
                    Sub => b.isub(x, y),
                    Mul => b.imul(x, y),
                    Mod => b.binary(BinaryOp::Srem, x, y),
                    _ => return no("intbin op"),
                }
            }
            OOp::BitBin(op, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                match op {
                    BitAnd => b.band(x, y),
                    BitOr => b.bor(x, y),
                    BitXor => b.bxor(x, y),
                    Shl | Shr | UShr => {
                        let s = b.band_imm(y, 31);
                        match op {
                            Shl => b.ishl(x, s),
                            Shr => b.sshr(x, s),
                            _ => {
                                let u = b.ushr(x, s);
                                b.unary(UnaryOp::Uext, Type::I64, u)
                            }
                        }
                    }
                    _ => return no("bitbin op"),
                }
            }
            OOp::ToI32(t, a) => {
                let a = self.v(*a)?;
                match t {
                    LTy::I64 => b.unary(UnaryOp::Trunc, Type::I32, a),
                    LTy::F64 => self.toi32(b, a)?,
                    LTy::I32 => a,
                    _ => return no("toi32 ty"),
                }
            }
            OOp::IntNeg(a) => {
                let a = self.v(*a)?;
                let t = b.ty(a);
                b.unary(UnaryOp::Ineg, t, a)
            }
            OOp::IntCmp(op, x, y) => {
                let (x, y) = (self.v(*x)?, self.v(*y)?);
                let cc = match op {
                    Lt => IntCC::Slt,
                    Le => IntCC::Sle,
                    Gt => IntCC::Sgt,
                    Ge => IntCC::Sge,
                    StrictEq | LooseEq => IntCC::Eq,
                    StrictNe | LooseNe => IntCC::Ne,
                    _ => return no("intcmp op"),
                };
                b.icmp(cc, x, y)
            }
            OOp::TypeofIs(eq, t, v) => {
                let r = self.call_typed(b, t, &[*v], Some(LTy::Bool))?;
                if *eq { r } else { let one = b_one(b); b.bxor(r, one) }
            }
            OOp::StrictEqNum(eq, v, x) => {
                let r = self.call_typed(b, "tsn2p_eqnum", &[*v, *x], Some(LTy::Bool))?;
                if *eq { r } else { let one = b_one(b); b.bxor(r, one) }
            }
            OOp::ToNumPrim(a) => self.call_typed(b, "tsn2p_tonum", &[*a], Some(LTy::F64))?,
            OOp::MathFn("tsn2_canon", a) => {
                let x = self.v(*a)?;
                let valid = b.fcmp(FloatCC::Eq, x, x);
                let nan = b.f64const(f64::NAN);
                b.select(valid, x, nan)
            }
            OOp::MathFn(f, a) => self.call_typed(b, f, &[*a], Some(dty))?,
            OOp::MathFn2(f, x, y) => self.call_typed(b, f, &[*x, *y], Some(dty))?,
            OOp::Cat(vs) => match vs.len() {
                0 => return no("cat0"),
                1 => self.call_typed(b, "tsn2_tostr", vs, Some(LTy::V))?,
                2 => self.call_typed(b, "tsn2_cat2", vs, Some(LTy::V))?,
                n => {
                    let a = self.argv(b, vs)?;
                    let c = b.iconst(Type::I32, n as i64);
                    self.rt(b, "tsn2_cat_n", "ip", 'v', &[c, a])?
                }
            },
            OOp::CatPart(t, v) => self.call_typed(b, if *t { "tsn2_catstr" } else { "tsn2_catpart" }, &[*v], Some(LTy::V))?,
            OOp::ArrLen(o) => {
                let o = self.v(*o)?;
                let p = self.obj(b, o);
                let n = b.load(Type::I32, MemFlags::trusted(), p, ARR_LEN);
                b.unary(UnaryOp::Uext, Type::I64, n)
            }
            OOp::TaLen(o) => {
                let o = self.v(*o)?;
                let p = self.obj(b, o);
                b.load(Type::I64, MemFlags::trusted(), p, TA_LEN)
            }
            OOp::ArrGet(o, k, false) if inline_on() && dty == LTy::V && matches!(self.ty(*k), LTy::I64 | LTy::I32) => {
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                let kv = if self.ty(*k) == LTy::I32 { b.unary(UnaryOp::Sext, Type::I64, kv) } else { kv };
                self.arr_geti_inline(b, ov, kv)?
            }
            OOp::ArrGet(o, k, c) => self.call_typed(b, &format!("tsn2p_arr_geti{}", if *c { "c" } else { "" }), &[*o, *k], Some(dty))?,
            OOp::ArrGetD(o, k, c) => self.call_typed(b, &format!("tsn2p_arr_getd{}", if *c { "c" } else { "" }), &[*o, *k], Some(dty))?,
            OOp::ArrGetShr(o, k) => self.call_typed(b, "tsn2p_shr_getd", &[*o, *k], Some(dty))?,
            OOp::ArrGetDN(o, k, c) => self.call_typed(b, &format!("tsn2p_arr_getdn{}", if *c { "c" } else { "" }), &[*o, *k], Some(dty))?,
            OOp::ArrGetIN(o, k, c) => self.call_typed(b, &format!("tsn2p_arr_getin{}", if *c { "c" } else { "" }), &[*o, *k], Some(dty))?,
            OOp::ArrGetFN(o, k) => self.call_typed(b, "tsn2p_arr_getfn", &[*o, *k], Some(dty))?,
            OOp::ArrGetF(o, k) => self.call_typed(b, "tsn2p_arr_getf", &[*o, *k], Some(dty))?,
            OOp::ArrGetV(o, k, c) => self.call_typed(b, &format!("tsn2p_arr_getv{}", if *c { "c" } else { "" }), &[*o, *k], Some(dty))?,
            OOp::ArrPush(o, v) => self.call_typed(b, "tsn2p_arr_push1", &[*o, *v], Some(dty))?,
            OOp::ArrPushF(o, v) => self.call_typed(b, "tsn2p_arr_pushf", &[*o, *v], Some(dty))?,
            OOp::ArrSet(o, k, v, c) => self.call_typed(b, &format!("tsn2p_arr_seti{}", if *c { "c" } else { "" }), &[*o, *k, *v], None)?,
            OOp::ArrSetD(o, k, v, c) => self.call_typed(b, &format!("tsn2p_arr_setd{}", if *c { "c" } else { "" }), &[*o, *k, *v], None)?,
            OOp::ArrSetV(o, k, v, c) => self.call_typed(b, &format!("tsn2p_arr_setv{}", if *c { "c" } else { "" }), &[*o, *k, *v], None)?,
            OOp::ArrSetF(o, k, v) => self.call_typed(b, "tsn2p_arr_setf", &[*o, *k, *v], None)?,
            OOp::LoadSlot(o, n, _) => {
                let o = self.v(*o)?;
                let p = self.obj(b, o);
                b.load(Type::I64, MemFlags::trusted(), p, OBJ_S + 8 * *n as i32)
            }
            OOp::StoreSlot(o, n, _, x) => {
                let (o, xv) = (self.v(*o)?, self.v(*x)?);
                let p = self.obj(b, o);
                b.store(MemFlags::trusted(), xv, p, OBJ_S + 8 * *n as i32);
                if self.fr.needs_wb(*x) {
                    // the card barrier when the value is a heap pointer (tsn2_isheapv)
                    let h = b.icmp_imm(IntCC::Uge, xv, (0xFFFAu64 << 48) as i64);
                    let wb = b.create_block();
                    let join = b.create_block();
                    b.brif(h, wb, &[], join, &[]);
                    b.switch_to_block(wb);
                    let slot = b.iadd_imm(p, (OBJ_S + 8 * *n as i32) as i64);
                    self.rt(b, "tsn2_wb", "p", '_', &[slot])?;
                    b.jump(join, &[]);
                    b.switch_to_block(join);
                }
                self.undef(b)
            }
            // proof rule (b) (TSN2_PMETHOD): nothing outside TSN2_VERIFY builds (`--check`; those are not Forge's)
            OOp::MethodChk(..) => self.undef(b),
            OOp::MethodChkN(o, k, _) => {
                // a nullish receiver throws as the method load does (TSN2_PMETHODN)
                let ov = self.v(*o)?;
                let u = b.icmp_imm(IntCC::Eq, ov, UNDEF);
                let n = b.icmp_imm(IntCC::Eq, ov, NULL);
                let nl = b.binary(BinaryOp::Bor, u, n);
                let cold = b.create_block();
                let join = b.create_block();
                b.set_cold(cold);
                b.brif(nl, cold, &[], join, &[]);
                b.switch_to_block(cold);
                let kp = self.key(b, *k);
                self.rt(b, "tsn2_getk", "vp", 'v', &[ov, kp])?;
                b.jump(join, &[]);
                b.switch_to_block(join);
                self.undef(b)
            }
            // an element of what is probably a typed array of kind ek (rt/tsn2_bytes.h; the key/value types pick the form)
            OOp::TaGet(o, k, ek, n) => {
                let kt = self.ty(*k);
                let (name, ps, ret) = match (*n, kt) {
                    (0, LTy::I64) => ("tsn2p_ta_get_i", "vvi", 'v'),
                    (0, LTy::F64) => ("tsn2p_ta_get_d", "vdi", 'v'),
                    (0, LTy::V) => ("tsn2p_ta_get_v", "vvi", 'v'),
                    (1, LTy::I64) => ("tsn2p_ta_getn_i", "vvi", 'd'),
                    (1, LTy::F64) => ("tsn2p_ta_getn_d", "vdi", 'd'),
                    (2, LTy::I64) => ("tsn2p_ta_geti32", "vvi", 'i'),
                    (3, LTy::I64) => ("tsn2p_ta_getw", "vvi", 'v'),
                    _ => return no(format!("TaGet ({n}, {kt:?})")),
                };
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                let rty = match ret { 'd' => Type::F64, 'i' => Type::I32, _ => Type::I64 };
                let inline = inline_on() && ta_inline_ek(*ek) && (*n <= 1 || (*n == 2 && *ek <= TA_EK_U32));
                let (slow, join) = (b.create_block(), b.create_block());
                let r = b.append_block_param(join, rty);
                b.set_cold(slow);
                if inline {
                    // (rt/tsn2_bytes.h tsn2p_ta_get_*: a typed array of this element kind, the index in bounds; anything
                    // else, past the end included, the call below)
                    let ki = self.ta_index(b, kv, kt, slow)?;
                    let a = self.ta_addr(b, ov, ki, *ek, slow);
                    let x = match *n {
                        2 => ta_load_i32(b, a, *ek),
                        _ => {
                            let d = ta_load_f64(b, a, *ek);
                            if *n == 0 { b.unary(UnaryOp::Bitcast, Type::I64, d) } else { d }
                        }
                    };
                    b.jump(join, &[x]);
                } else {
                    b.jump(slow, &[]);
                }
                b.switch_to_block(slow);
                let e = b.iconst(Type::I32, *ek as i64);
                let x = self.rt(b, name, ps, ret, &[ov, kv, e])?;
                b.jump(join, &[x]);
                b.switch_to_block(join);
                r
            }
            OOp::TaSet(o, k, x, ek) => {
                let (kt, xt) = (self.ty(*k), self.ty(*x));
                let (name, ps) = match (kt, xt) {
                    (LTy::I64, LTy::F64) => ("tsn2p_ta_set_i", "vvdi"),
                    (LTy::I64, LTy::I64) => ("tsn2p_ta_set_ii", "vvvi"),
                    (LTy::I64, LTy::V) => ("tsn2p_ta_set_iv", "vvvi"),
                    (LTy::F64, LTy::F64) => ("tsn2p_ta_set_d", "vddi"),
                    (LTy::F64, LTy::I64) => ("tsn2p_ta_set_di", "vdvi"),
                    (LTy::F64, LTy::V) => ("tsn2p_ta_set_dv", "vdvi"),
                    (LTy::V, LTy::F64) => ("tsn2p_ta_set_vd", "vvdi"),
                    (LTy::V, LTy::I64) => ("tsn2p_ta_set_vi", "vvvi"),
                    (LTy::V, LTy::V) => ("tsn2p_ta_set_vv", "vvvi"),
                    _ => return no(format!("TaSet ({kt:?}, {xt:?})")),
                };
                let (ov, kv, xv) = (self.v(*o)?, self.v(*k)?, self.v(*x)?);
                let (slow, join) = (b.create_block(), b.create_block());
                b.set_cold(slow);
                if inline_on() && ta_inline_ek(*ek) && *ek != TA_EK_U8C {
                    // (rt/tsn2_bytes.h tsn2p_ta_set_*: the element converted as tsn2p_ek_store_fast does; a value that is
                    // no number (ToNumber may run user code), another array, an index out of bounds: the call below)
                    let ki = self.ta_index(b, kv, kt, slow)?;
                    let a = self.ta_addr(b, ov, ki, *ek, slow);
                    match xt {
                        LTy::I64 if *ek <= TA_EK_U32 => {
                            let t = if *ek == TA_EK_I8 || *ek == TA_EK_U8 { Type::I8 } else if *ek <= TA_EK_U16 { Type::I16 } else { Type::I32 };
                            let y = b.unary(UnaryOp::Trunc, t, xv);
                            b.store(MemFlags::trusted(), y, a, 0);
                        }
                        _ => {
                            let d = match xt {
                                LTy::F64 => xv,
                                LTy::I64 => b.unary(UnaryOp::SToF, Type::F64, xv),
                                _ => {
                                    let ok = self.isnum(b, xv);
                                    let c = b.create_block();
                                    b.brif(ok, c, &[], slow, &[]);
                                    b.switch_to_block(c);
                                    b.unary(UnaryOp::Bitcast, Type::F64, xv)
                                }
                            };
                            match *ek {
                                TA_EK_F64 => b.store(MemFlags::trusted(), d, a, 0),
                                TA_EK_F32 => {
                                    let f = b.unary(UnaryOp::FDemote, Type::F32, d);
                                    b.store(MemFlags::trusted(), f, a, 0);
                                }
                                ek => {
                                    let i = self.toi32(b, d)?;
                                    let t = if ek == TA_EK_I8 || ek == TA_EK_U8 { Type::I8 } else if ek <= TA_EK_U16 { Type::I16 } else { Type::I32 };
                                    let y = if t == Type::I32 { i } else { b.unary(UnaryOp::Trunc, t, i) };
                                    b.store(MemFlags::trusted(), y, a, 0);
                                }
                            }
                        }
                    }
                    b.jump(join, &[]);
                } else {
                    b.jump(slow, &[]);
                }
                b.switch_to_block(slow);
                let e = b.iconst(Type::I32, *ek as i64);
                self.rt(b, name, ps, '_', &[ov, kv, xv, e])?;
                b.jump(join, &[]);
                b.switch_to_block(join);
                self.undef(b)
            }
            OOp::StartsWithCatM(m, o, k, [x, y]) => {
                let kp = self.key(b, *k);
                let av = [self.v(*m)?, self.v(*o)?, kp, self.v(*x)?, self.v(*y)?];
                self.rt(b, "tsn2p_startswith_cat2_loaded", "vvpvv", 'v', &av)?
            }
            OOp::StartsWithCat(site, o, [x, y]) => {
                let (o, x, y) = (self.v(*o)?, self.v(*x)?, self.v(*y)?);
                if let Some((n, k)) = site {
                    let kp = self.key(b, *k);
                    let pic = self.ic(b, "pic", *n);
                    self.rt(b, "tsn2p_startswith_cat2_maybe", "vppvv", 'v', &[o, kp, pic, x, y])?
                } else {
                    self.rt(b, "tsn2p_startswith_cat2", "vvv", 'b', &[o, x, y])?
                }
            }
            // a String.prototype method of a proven string with typed arguments (rt/tsn2_strfn.h; lir_opt.rs STR_TYPED)
            OOp::StrFn(f, rty, o, args) => {
                let row = super::super::lir_opt::STR_TYPED.iter().find(|r| r.1 == *f).ok_or("StrFn row")?;
                let mut vs = vec![self.v(*o)?];
                let mut ps = String::from("v");
                for (j, k) in row.3.chars().enumerate() {
                    let x = match args.get(j) {
                        Some(&(t, x)) => {
                            let xv = self.v(x)?;
                            match (k, t) {
                                ('i', LTy::F64) => self.rt(b, "tsn2p_ti", "d", 'v', &[xv])?,
                                ('i', LTy::I32) => b.unary(UnaryOp::Sext, Type::I64, xv),
                                ('i', LTy::I64) | ('v', LTy::V) | ('d', LTy::F64) => xv,
                                _ => return no(format!("StrFn arg {k} {t:?}")),
                            }
                        }
                        None => match row.4[j] {
                            "0" => if k == 'd' { b.f64const(0.0) } else { b.iconst(Type::I64, 0) },
                            "INT64_MAX" => b.iconst(Type::I64, i64::MAX),
                            "TSN2_UNDEF" => b.iconst(Type::I64, UNDEF),
                            d => return no(format!("StrFn default {d}")),
                        },
                    };
                    ps.push(if k == 'd' { 'd' } else { 'v' });
                    vs.push(x);
                }
                let ret = match rty { LTy::Bool => 'b', LTy::V | LTy::I64 => 'v', _ => return no("StrFn result") };
                self.rt(b, f, &ps, ret, &vs)?
            }
            OOp::LocalGet(n) => b.use_var(self.locals[*n as usize]),
            OOp::LocalSet(n, x) => {
                let xv = self.v(*x)?;
                b.def_var(self.locals[*n as usize], xv);
                self.undef(b)
            }
            OOp::GetM(n, o, k) | OOp::LoadM(n, o, k, super::super::lir_opt::LoadMK::GetterField(..)) => {
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let pic = self.ic(b, "pic", *n);
                if self.strs.list[*k as usize] == "length" || !inline_on() {
                    let nm = if self.strs.list[*k as usize] == "length" { "tsn2p_get_len" } else { "tsn2p_getm" };
                    self.rt(b, nm, "vpp", 'v', &[ov, kp, pic])?
                } else {
                    self.getm_inline(b, ov, kp, pic)?
                }
            }
            // (splice / map: special to emit_c.rs only; lir_opt.rs `emit` calls tsn2p_callm)
            OOp::CallM(n, o, k, args) if !special_callm(&self.strs.list[*k as usize], args.len()) || ["splice", "map"].contains(&self.strs.list[*k as usize].as_str()) => {
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let pic = self.ic(b, "pic", *n);
                let c = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                self.rt(b, "tsn2p_callm", "vppip", 'v', &[ov, kp, pic, c, a])?
            }
            OOp::Call { d, env, this, args } => {
                let env = match env {
                    Some(fv) => {
                        let fv = self.v(*fv)?;
                        let p = self.obj(b, fv);
                        b.iadd_imm(p, FN_ENV as i64)
                    }
                    None => b.iconst(Type::I64, 0),
                };
                let this = match this {
                    Some(t) => self.v(*t)?,
                    None => b.iconst(Type::I64, UNDEF),
                };
                let mut av = vec![env, this, b.iconst(Type::I64, UNDEF)];
                for a in args {
                    av.push(self.v(*a)?);
                }
                let ptys: Vec<LTy> = args.iter().map(|a| self.ty(*a)).collect();
                let sig = self.fn_sig(&ptys, dty);
                let name = fname(*d);
                self.refs.insert(name.clone());
                self.call(b, &name, sig, &av).unwrap()
            }
            OOp::ConstI32(k) => b.iconst(Type::I32, *k as i64),
            // a runtime variable read (`tsn2_gp_<name>`: a pinned global, pins.rs)
            OOp::Raw(t, xs, _) if xs.is_empty() && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') && rtsyms().ext.contains(t.as_str()) => {
                let a = self.import_data_b(b, t);
                b.load(ir_ty(dty), MemFlags::trusted(), a, 0)
            }
            OOp::LitTree(t) => self.lit_tree(b, t)?,
            // a DataView read (lir_opt.rs `emit`) as one call of its out-of-line form (rt/tsn2_bytes.h tsn2p_dvget_*)
            OOp::DvGet { site, o, off, off_ty, ek, le, le_val, key, ret } if self.ty(*o) == LTy::V && self.ty(*off) == *off_ty && le_val.is_none_or(|v| self.ty(v) == LTy::V) && *ret == dty => {
                let ov = self.v(*o)?;
                let x = self.v(*off)?;
                let offb = self.box_as(b, *off_ty, x)?;
                let (lev, argc) = match (*le, *le_val) {
                    (Some(0), _) => (FALSE, 1),
                    (Some(1), _) => (FALSE, 2),
                    (Some(2), _) => (TRUE, 2),
                    (Some(3), _) => (UNDEF, 2),
                    (_, Some(_)) => (0, 2),
                    _ => (FALSE, 1),
                };
                let lev = match (*le, *le_val) {
                    (None | Some(4..), Some(v)) => self.v(v)?,
                    _ => b.iconst(Type::I64, lev),
                };
                let (nm, r) = match ret {
                    LTy::I32 => ("tsn2p_dvget_i32", 'i'),
                    LTy::I64 => ("tsn2p_dvget_i64", 'v'),
                    LTy::F64 => ("tsn2p_dvget_d", 'd'),
                    _ => ("tsn2p_dvget_v", 'v'),
                };
                let rty = match r { 'i' => Type::I32, 'd' => Type::F64, _ => Type::I64 };
                // the byte order when the call says it as a constant (undefined / false: big-endian)
                let little = match (*le, *le_val) {
                    (Some(0 | 1 | 3), _) => Some(false),
                    (Some(2), _) => Some(true),
                    _ => None,
                };
                let (slow, join) = (b.create_block(), b.create_block());
                let res = b.append_block_param(join, rty);
                b.set_cold(slow);
                match little {
                    Some(little) if inline_on() && *ek <= TA_EK_F64 && *ek != TA_EK_U8C && matches!(off_ty, LTy::I64 | LTy::F64 | LTy::V) && (*ek < TA_EK_F32 || matches!(ret, LTy::F64 | LTy::V)) => {
                        // (rt/tsn2_bytes.h TSN2P_DVGET: a DataView of the original class, the offset an index with the
                        // element inside the view; anything else: the call below)
                        let j = self.ta_index(b, x, *off_ty, slow)?;
                        let a = self.dv_addr(b, ov, j, ta_size(*ek), slow);
                        let x = dv_load(b, a, *ek, little);
                        let x = match (r, *ek) {
                            ('d', TA_EK_F32 | TA_EK_F64) => x,
                            (_, TA_EK_F32 | TA_EK_F64) => b.unary(UnaryOp::Bitcast, Type::I64, x),
                            ('i', _) => b.unary(UnaryOp::Trunc, Type::I32, x),
                            ('d', _) => b.unary(UnaryOp::SToF, Type::F64, x),
                            ('v', _) if *ret == LTy::I64 => x,
                            _ => {
                                let d = b.unary(UnaryOp::SToF, Type::F64, x);
                                b.unary(UnaryOp::Bitcast, Type::I64, d)
                            }
                        };
                        b.jump(join, &[x]);
                    }
                    _ => b.jump(slow, &[]),
                }
                b.switch_to_block(slow);
                let ekv = b.iconst(Type::I32, *ek as i64);
                let argc = b.iconst(Type::I32, argc);
                let kp = self.key(b, *key);
                let pic = self.ic(b, "pic", *site);
                let y = self.rt(b, nm, "vvivipp", r, &[ov, offb, ekv, lev, argc, kp, pic])?;
                b.jump(join, &[y]);
                b.switch_to_block(join);
                res
            }
            // `new C(...)` of a class whose instances have a predicted layout (lir_opt.rs `emit`): the instance from the
            // class's cache, then the constructor's body on it; a callee that is no object: the generic construct (throws)
            OOp::NewInst { d, ctor, keys, args, ret, text, kinds, stk: None, guard, .. } => {
                let c = self.v(*ctor)?;
                let (yes, no_b, join) = (b.create_block(), b.create_block(), b.create_block());
                let r = b.append_block_param(join, Type::I64);
                let s48 = b_i64(b, 48);
                let top = b.ushr(c, s48);
                let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
                b.brif(isobj, yes, &[], no_b, &[]);
                b.switch_to_block(yes);
                let hc = self.glue_addr(b, &super::super::lir_opt::hci(*d), 0);
                let n = b.iconst(Type::I32, keys.len() as i64);
                let kl = if keys.is_empty() {
                    b.iconst(Type::I64, 0)
                } else {
                    let xs: Vec<Option<Symbol>> = keys
                        .iter()
                        .map(|&k| {
                            let name = format!("ks{}", &kname(&self.strs.list[k as usize])[1..]);
                            self.refs.insert(name.clone());
                            Some(Symbol::Data(self.m.declare_data(&name, Linkage::Import, DataKind::Writable)))
                        })
                        .collect();
                    let a = self.ptr_array(&xs);
                    b.symbol_addr(Symbol::Data(a), 0)
                };
                let kk = if kinds.is_empty() {
                    b.iconst(Type::I64, 0)
                } else {
                    let a = self.const_data(kinds.clone(), vec![], 1);
                    b.symbol_addr(Symbol::Data(a), 0)
                };
                let o = if *guard {
                    let ge = self.glue_addr(b, &super::super::lir_opt::hge(*d), 0);
                    self.rt(b, "tsn2p_new_inst_g", "vppipp", 'v', &[c, hc, ge, n, kl, kk])?
                } else {
                    self.rt(b, "tsn2p_new_inst", "vpipp", 'v', &[c, hc, n, kl, kk])?
                };
                let g = self.import_data_b(b, "tsn2_pend");
                let pend = b.load(Type::I8, MemFlags::trusted(), g, 0);
                let (run, done) = (b.create_block(), b.create_block());
                b.brif(pend, done, &[], run, &[]);
                b.switch_to_block(run);
                let p = self.obj(b, c);
                let env = b.iadd_imm(p, FN_ENV as i64);
                let mut av = vec![env, o, c];
                for a in args {
                    av.push(self.v(*a)?);
                }
                let ptys: Vec<LTy> = args.iter().map(|a| self.ty(*a)).collect();
                self.direct(b, *d, &ptys, *ret, &av);
                b.jump(done, &[]);
                b.switch_to_block(done);
                b.jump(join, &[o]);
                b.switch_to_block(no_b);
                let z = b.iconst(Type::I32, 0);
                let np = b.iconst(Type::I64, 0);
                let tk = self.key(b, *text);
                let x = self.rt(b, "tsn2_construct", "vipvp", 'v', &[c, z, np, c, tk])?;
                b.jump(join, &[x]);
                b.switch_to_block(join);
                r
            }
            OOp::StrCharCode(o, k) if self.ty(*o) == LTy::V && self.ty(*k) == LTy::F64 && dty == LTy::F64 => {
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                self.rt(b, "tsn2p_charcode", "vd", 'd', &[ov, kv])?
            }
            OOp::Raw(t, xs, _) => match self.raw(b, t, xs, dty)? {
                Some(v) => v,
                None => self.thunk(b, op, dst).map_err(|_| format!("raw:{}", t.split(['(', ' ']).next().unwrap_or("")))?,
            },
            OOp::Trap(at, hit) => {
                let msg = self.cstr(b, at);
                self.rt(b, if *hit { "tsn2p_unreach_hit" } else { "tsn2p_unreachable" }, "p", '_', &[msg])?;
                self.undef(b)
            }
            OOp::LoadM(n, o, k, mk) => {
                use super::super::lir_opt::LoadMK;
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let pic = self.ic(b, "pic", *n);
                match mk {
                    LoadMK::Test(t) => {
                        // the class test passes: TSN2_HOLE (the native runs), else the method through the cache
                        let hit = self.rt(b, t, "v", 'b', &[ov])?;
                        let (yes, nob, join) = (b.create_block(), b.create_block(), b.create_block());
                        let r = b.append_block_param(join, Type::I64);
                        b.brif(hit, yes, &[], nob, &[]);
                        b.switch_to_block(yes);
                        let h = b.iconst(Type::I64, (0xFFF9u64 << 48 | 5) as i64);
                        b.jump(join, &[h]);
                        b.switch_to_block(nob);
                        let m = self.rt(b, "tsn2p_loadm", "vpp", 'v', &[ov, kp, pic])?;
                        b.jump(join, &[m]);
                        b.switch_to_block(join);
                        r
                    }
                    LoadMK::Proto => self.rt(b, "tsn2p_getmp", "vpp", 'v', &[ov, kp, pic])?,
                    LoadMK::Str => self.rt(b, "tsn2p_loadm_s", "vpp", 'v', &[ov, kp, pic])?,
                    _ => self.rt(b, "tsn2p_loadm", "vpp", 'v', &[ov, kp, pic])?,
                }
            }
            OOp::PrivGet(n, o, k) => {
                let (ov, kv) = (self.v(*o)?, self.v(*k)?);
                let pic = self.ic(b, "pic", *n);
                self.rt(b, "tsn2p_priv_get", "vvp", 'v', &[ov, kv, pic])?
            }
            OOp::PrivSet(n, o, k, x) => {
                let (ov, kv, xv) = (self.v(*o)?, self.v(*k)?, self.v(*x)?);
                let pic = self.ic(b, "pic", *n);
                self.rt(b, "tsn2p_priv_set", "vvvp", 'v', &[ov, kv, xv, pic])?
            }
            OOp::GetGuard(n, o, k, list) => {
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                if list.is_empty() {
                    self.rt(b, "tsn2_get_o", "vpp", 'v', &[ov, kp, ic])?
                } else {
                    // the receiver's class against each shape's cached class: its slot; else the generic [[Get]]
                    let join = b.create_block();
                    let r = b.append_block_param(join, Type::I64);
                    let slow = b.create_block();
                    let p = self.obj(b, ov);
                    let s48 = b_i64(b, 48); let top = b.ushr(ov, s48);
                    let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
                    let chk = b.create_block();
                    b.brif(isobj, chk, &[], slow, &[]);
                    b.switch_to_block(chk);
                    let h = b.load(Type::I64, MemFlags::trusted(), p, 0);
                    for (sh, slot) in list {
                        let va = self.glue_addr(b, &format!("v{}", sh.cname()), 0);
                        let vh = b.load(Type::I64, MemFlags::trusted(), va, 0);
                        let eq = b.icmp(IntCC::Eq, h, vh);
                        let (hit, next) = (b.create_block(), b.create_block());
                        b.brif(eq, hit, &[], next, &[]);
                        b.switch_to_block(hit);
                        let x = b.load(Type::I64, MemFlags::trusted(), p, OBJ_S + 8 * *slot as i32);
                        b.jump(join, &[x]);
                        b.switch_to_block(next);
                    }
                    b.jump(slow, &[]);
                    b.switch_to_block(slow);
                    let g = self.rt(b, "tsn2_get", "vpp", 'v', &[ov, kp, ic])?;
                    b.jump(join, &[g]);
                    b.switch_to_block(join);
                    r
                }
            }
            OOp::NewLit(sh, slots, vs, None, far) => {
                // the slots are stored before anything that may allocate or call (tsn2_gc.h): no barrier
                let o = if *far {
                    let sd = self.glue_addr(b, &format!("sd{}", sh.cname()), 0);
                    self.rt(b, "tsn2p_lit_alloc_sd", "p", 'p', &[sd])?
                } else {
                    let hc = self.shape_hc(b, &sh.cname())?;
                    let cap = b.iconst(Type::I32, sh.cap as i64);
                    self.rt(b, "tsn2p_lit_alloc", "pi", 'p', &[hc, cap])?
                };
                for (k, x) in slots.iter().zip(vs) {
                    let xv = self.v(*x)?;
                    b.store(MemFlags::trusted(), xv, o, OBJ_S + 8 * *k as i32);
                }
                let tag = b.iconst(Type::I64, (0xFFFCu64 << 48) as i64);
                b.bor(o, tag)
            }
            OOp::CallMaybe { d, f: fv, this, args, ret } => {
                // a function object: its direct entry; else [[Call]] (which throws) and a zero result
                let fv = self.v(*fv)?;
                let this = match this {
                    Some(t) => self.v(*t)?,
                    None => b.iconst(Type::I64, UNDEF),
                };
                let s48 = b_i64(b, 48); let top = b.ushr(fv, s48);
                let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
                let (yes, nob, join) = (b.create_block(), b.create_block(), b.create_block());
                let r = b.append_block_param(join, ir_ty(*ret));
                b.brif(isobj, yes, &[], nob, &[]);
                b.switch_to_block(yes);
                let p = self.obj(b, fv);
                let env = b.iadd_imm(p, FN_ENV as i64);
                let mut av = vec![env, this, b.iconst(Type::I64, UNDEF)];
                for a in args {
                    av.push(self.v(*a)?);
                }
                let ptys: Vec<LTy> = args.iter().map(|a| self.ty(*a)).collect();
                let x = self.direct(b, *d, &ptys, *ret, &av);
                b.jump(join, &[x]);
                b.switch_to_block(nob);
                let z = b.iconst(Type::I32, 0);
                let np = b.iconst(Type::I64, 0);
                self.rt(b, "tsn2_call", "vvip", 'v', &[fv, this, z, np])?;
                let none = match ret {
                    LTy::V => b.iconst(Type::I64, UNDEF),
                    LTy::F64 => b.f64const(0.0),
                    t => b.iconst(ir_ty(*t), 0),
                };
                b.jump(join, &[none]);
                b.switch_to_block(join);
                r
            }
            OOp::CallM(n, o, k, args) if special_callm(&self.strs.list[*k as usize], args.len()) && !["splice", "map"].contains(&self.strs.list[*k as usize].as_str()) => {
                let ks = self.strs.list[*k as usize].clone();
                let nm = match (ks.as_str(), args.len()) {
                    ("fromCharCode", 1) => "tsn2p_callm_fcc".to_string(),
                    ("substring" | "slice", 2) => "tsn2p_callm_sub".to_string(),
                    ("get", 1) => "tsn2p_coll_get".into(),
                    ("has", 1) => "tsn2p_coll_has".into(),
                    ("delete", 1) => "tsn2p_coll_del".into(),
                    ("add", 1) => "tsn2p_coll_sadd".into(),
                    ("set", 2) => "tsn2p_coll_set".into(),
                    ("charCodeAt", 1) => "tsn2p_callm_cca".into(),
                    (m, _) => format!("tsn2p_callm_{m}"),
                };
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let pic = self.ic(b, "pic", *n);
                let mut av = vec![ov, kp, pic];
                let mut ps = String::from("vpp");
                for a in args {
                    av.push(self.v(*a)?);
                    ps.push(letter(self.ty(*a)));
                }
                self.rt(b, &nm, &ps, letter(dty), &av)?
            }
            OOp::CallNative(f, o, args) if args.len() == 1 && NUM_FAST.contains(f) => {
                // a number argument inline (lir_opt.rs NUM_FAST), anything else through the native
                let a = self.v(args[0])?;
                let _ = o;
                let (num, other, join) = (b.create_block(), b.create_block(), b.create_block());
                let r = b.append_block_param(join, Type::I64);
                let isn = b.icmp_imm(IntCC::Ult, a, (0xFFF9u64 << 48) as i64);
                b.brif(isn, num, &[], other, &[]);
                b.switch_to_block(num);
                let d = b.unary(UnaryOp::Bitcast, Type::F64, a);
                let x = match *f {
                    "tsn2_number_call" => a,
                    "tsn2_number_isinteger" => {
                        let ab = b.unary(UnaryOp::Fabs, Type::F64, d);
                        let lim = b.f64const(9007199254740992.0);
                        let small = b.fcmp(FloatCC::Lt, ab, lim);
                        let t = b.unary(UnaryOp::FTrunc, Type::F64, d);
                        let int = b.fcmp(FloatCC::Eq, t, d);
                        let z = b.binary(BinaryOp::Fsub, d, d);
                        let zero = b.f64const(0.0);
                        let fin = b.fcmp(FloatCC::Eq, z, zero);
                        let c = b.select(small, int, fin);
                        self.bool_v(b, c)
                    }
                    "tsn2_number_isnan" | "tsn2_global_isnan" => {
                        let c = b.fcmp(FloatCC::Ne, d, d);
                        self.bool_v(b, c)
                    }
                    _ => {
                        let z = b.binary(BinaryOp::Fsub, d, d);
                        let zero = b.f64const(0.0);
                        let c = b.fcmp(FloatCC::Eq, z, zero);
                        self.bool_v(b, c)
                    }
                };
                b.jump(join, &[x]);
                b.switch_to_block(other);
                let y = if f.starts_with("tsn2_number_is") {
                    b.iconst(Type::I64, FALSE)
                } else {
                    let Some(fs) = rt_sym(f) else { return no(format!("rt:{f}")) };
                    let fid = self.import_fn(&fs, sig_of("pvip", 'v'));
                    let fp = b.symbol_addr(Symbol::Func(fid), 0);
                    self.rt(b, "tsn2_native1", "pv", 'v', &[fp, a])?
                };
                b.jump(join, &[y]);
                b.switch_to_block(join);
                r
            }
            OOp::CallNative(f, o, args) if !f.contains("+x") => {
                let ov = self.v(*o)?;
                let z = b.iconst(Type::I64, 0);
                let c = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                self.rt(b, f, "pvip", 'v', &[z, ov, c, a])?
            }
            OOp::CallMF(m, o, k, args) => {
                let ks = self.strs.list[*k as usize].clone();
                let (mv, ov) = (self.v(*m)?, self.v(*o)?);
                let kp = self.key(b, *k);
                match (ks.as_str(), args.len()) {
                    ("substring" | "slice", 2) | ("floor" | "ceil" | "round" | "abs" | "trunc" | "sign" | "clz32", 1) | ("max" | "min" | "imul", 2) | ("charCodeAt", 1) => {
                        let nm = match ks.as_str() {
                            "substring" | "slice" => "tsn2p_callmf_sub".to_string(),
                            "charCodeAt" => "tsn2p_callmf_cca".to_string(),
                            m => format!("tsn2p_callmf_{m}"),
                        };
                        let mut av = vec![mv, ov, kp];
                        let mut ps = String::from("vvp");
                        for a in args {
                            av.push(self.v(*a)?);
                            ps.push(letter(self.ty(*a)));
                        }
                        self.rt(b, &nm, &ps, letter(dty), &av)?
                    }
                    _ => {
                        let c = b.iconst(Type::I32, args.len() as i64);
                        let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                        self.rt(b, "tsn2p_callmf", "vvpip", 'v', &[mv, ov, kp, c, a])?
                    }
                }
            }
            OOp::CallMD(n, o, k, d, args, va, ret) => {
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let pic = self.ic(b, "pic", *n);
                let get = if crate::predict::conames_on() && std::env::var("TSN_V2_CONAMES_GETMPD").map_or(true, |v| v != "0") { "tsn2p_getmpd" } else { "tsn2p_getmp" };
                let fv = self.rt(b, get, "vpp", 'v', &[ov, kp, pic])?;
                self.method_direct(b, fv, ov, kp, *d, args, va, *ret)?
            }
            OOp::CallMDF(m, o, k, d, args, va, ret) => {
                let (fv, ov) = (self.v(*m)?, self.v(*o)?);
                let kp = self.key(b, *k);
                self.method_direct(b, fv, ov, kp, *d, args, va, *ret)?
            }
            OOp::SetGuard(n, o, k, list, x) => {
                let (ov, xv) = (self.v(*o)?, self.v(*x)?);
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                let wb = self.fr.needs_wb(*x);
                let join = b.create_block();
                let slow = b.create_block();
                let p = self.obj(b, ov);
                let s48 = b_i64(b, 48);
                let top = b.ushr(ov, s48);
                let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
                let chk = b.create_block();
                b.brif(isobj, chk, &[], slow, &[]);
                b.switch_to_block(chk);
                let h = b.load(Type::I64, MemFlags::trusted(), p, 0);
                for (sh, slot) in list {
                    let va = self.glue_addr(b, &format!("v{}", sh.cname()), 0);
                    let vh = b.load(Type::I64, MemFlags::trusted(), va, 0);
                    let eq = b.icmp(IntCC::Eq, h, vh);
                    let (hit, next) = (b.create_block(), b.create_block());
                    b.brif(eq, hit, &[], next, &[]);
                    b.switch_to_block(hit);
                    let off = OBJ_S + 8 * *slot as i32;
                    b.store(MemFlags::trusted(), xv, p, off);
                    if wb {
                        self.barrier(b, p, off, xv)?;
                    }
                    b.jump(join, &[]);
                    b.switch_to_block(next);
                }
                b.jump(slow, &[]);
                b.switch_to_block(slow);
                let nm = if wb { "tsn2_set_wb" } else if self.fr.boxed[*x as usize] { "tsn2_setn" } else { "tsn2_set" };
                self.rt(b, nm, "vpvp", '_', &[ov, kp, xv, ic])?;
                b.jump(join, &[]);
                b.switch_to_block(join);
                self.undef(b)
            }
            OOp::StrLen(o) => {
                let o = self.v(*o)?;
                let p = self.obj(b, o);
                let n = b.load(Type::I32, MemFlags::trusted(), p, 0);
                b.unary(UnaryOp::Uext, Type::I64, n)
            }
            OOp::InstGet { o, slot, proven: true, .. } => {
                let o = self.v(*o)?;
                let p = self.obj(b, o);
                b.load(Type::I64, MemFlags::trusted(), p, OBJ_S + 8 * *slot as i32)
            }
            OOp::InstGet { site: n, o, k, d, slot, .. } => {
                // the instance class of constructor d (hci_<d>): the slot; else the generic [[Get]]
                let ov = self.v(*o)?;
                let (hit, slow, join) = (b.create_block(), b.create_block(), b.create_block());
                let r = b.append_block_param(join, Type::I64);
                let p = self.is_class(b, ov, &format!("hci_{:016x}", d.0), hit, slow);
                b.switch_to_block(hit);
                let x = b.load(Type::I64, MemFlags::trusted(), p, OBJ_S + 8 * *slot as i32);
                b.jump(join, &[x]);
                b.switch_to_block(slow);
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                let g = self.rt(b, "tsn2_get", "vpp", 'v', &[ov, kp, ic])?;
                b.jump(join, &[g]);
                b.switch_to_block(join);
                r
            }
            OOp::InstSet { o, slot, v, proven: true, kind, .. } => {
                let (ov, xv) = (self.v(*o)?, self.v(*v)?);
                let p = self.obj(b, ov);
                let off = OBJ_S + 8 * *slot as i32;
                b.store(MemFlags::trusted(), xv, p, off);
                if self.fr.needs_wb(*v) {
                    self.barrier(b, p, off, xv)?;
                }
                if *kind != 0 && !self.fr.boxed[*v as usize] {
                    let sl = b.iconst(Type::I32, *slot as i64);
                    self.kinded(b, xv, "tsn2_kind_w", "pip", &[p, sl, xv])?;
                }
                self.undef(b)
            }
            OOp::InstSet { site: n, o, k, d, slot, v, kind, .. } => {
                let (ov, xv) = (self.v(*o)?, self.v(*v)?);
                let (hit, slow, join) = (b.create_block(), b.create_block(), b.create_block());
                let p = self.is_class(b, ov, &format!("hci_{:016x}", d.0), hit, slow);
                b.switch_to_block(hit);
                let off = OBJ_S + 8 * *slot as i32;
                b.store(MemFlags::trusted(), xv, p, off);
                if self.fr.needs_wb(*v) {
                    self.barrier(b, p, off, xv)?;
                }
                if *kind != 0 && !self.fr.boxed[*v as usize] {
                    self.kinded(b, xv, "tsn2_kind_break", "p", &[p])?;
                }
                b.jump(join, &[]);
                b.switch_to_block(slow);
                let kp = self.key(b, *k);
                let ic = self.ic(b, "ic", *n);
                let nm = if self.fr.needs_wb(*v) { "tsn2_set_wb" } else if self.fr.boxed[*v as usize] { "tsn2_setn" } else { "tsn2_set" };
                self.rt(b, nm, "vpvp", '_', &[ov, kp, xv, ic])?;
                b.jump(join, &[]);
                b.switch_to_block(join);
                self.undef(b)
            }
            OOp::InstDef { o, kv, k, d, slot, v, named, proven, kind } => {
                let (ov, xv) = (self.v(*o)?, self.v(*v)?);
                let (hit, slow, join) = (b.create_block(), b.create_block(), b.create_block());
                let p = if *proven {
                    let p = self.obj(b, ov);
                    b.jump(hit, &[]);
                    p
                } else {
                    self.is_class(b, ov, &format!("hci_{:016x}", d.0), hit, slow)
                };
                b.switch_to_block(hit);
                if *named {
                    let kp = self.key(b, *k);
                    let e = self.cstr(b, "");
                    self.rt(b, "tsn2_fn_setname", "vpp", '_', &[xv, kp, e])?;
                }
                let off = OBJ_S + 8 * *slot as i32;
                b.store(MemFlags::trusted(), xv, p, off);
                if self.fr.needs_wb(*v) {
                    self.barrier(b, p, off, xv)?;
                }
                if *kind != 0 && !self.fr.boxed[*v as usize] {
                    if *proven {
                        let sl = b.iconst(Type::I32, *slot as i64);
                        self.kinded(b, xv, "tsn2_kind_w", "pip", &[p, sl, xv])?;
                    } else {
                        self.kinded(b, xv, "tsn2_kind_break", "p", &[p])?;
                    }
                }
                b.jump(join, &[]);
                b.switch_to_block(slow);
                if !*proven {
                    let kvv = self.v(*kv)?;
                    self.rt(b, "tsn2_def_field", "vvv", 'v', &[ov, kvv, xv])?;
                }
                b.jump(join, &[]);
                b.switch_to_block(join);
                self.undef(b)
            }
            OOp::CallNativeSM(f, m, o, k, args) => {
                // the class test passed at the LoadM (TSN2_HOLE): the native; else the method loaded
                let (mv, ov) = (self.v(*m)?, self.v(*o)?);
                let (fast, gnr, join) = (b.create_block(), b.create_block(), b.create_block());
                let r = b.append_block_param(join, Type::I64);
                let hole = b.icmp_imm(IntCC::Eq, mv, (0xFFF9u64 << 48 | 5) as i64);
                b.brif(hole, fast, &[], gnr, &[]);
                b.switch_to_block(fast);
                let x = if let Some(c) = f.strip_prefix("tsn2_collm_") {
                    let mut av = vec![ov];
                    let mut ps = String::from("v");
                    for a in args {
                        av.push(self.v(*a)?);
                        ps.push(letter(self.ty(*a)));
                    }
                    self.rt(b, &format!("tsn2p_cmd_{c}"), &ps, 'v', &av)?
                } else {
                    let z = b.iconst(Type::I64, 0);
                    let c = b.iconst(Type::I32, args.len() as i64);
                    let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                    self.rt(b, f, "pvip", 'v', &[z, ov, c, a])?
                };
                b.jump(join, &[x]);
                b.switch_to_block(gnr);
                let kp = self.key(b, *k);
                let c = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                let y = self.rt(b, "tsn2p_callmf", "vvpip", 'v', &[mv, ov, kp, c, a])?;
                b.jump(join, &[y]);
                b.switch_to_block(join);
                r
            }
            OOp::SmallSetNew(n) | OOp::SmallSetHas(n, _) | OOp::SmallSetAdd(n, _) => {
                let slot = *self.sets.entry(*n).or_insert_with(|| b.func.create_stack_slot(16, 8));
                let rec = b.stack_addr(slot, 0);
                match op {
                    OOp::SmallSetNew(_) => self.rt(b, "tsn2_local_set_new", "p", 'v', &[rec])?,
                    OOp::SmallSetHas(_, v) => self.rt(b, "tsn2_local_set_has", "pv", 'v', &[rec, self.v(*v)?])?,
                    OOp::SmallSetAdd(_, v) => self.rt(b, "tsn2_local_set_add", "pv", 'v', &[rec, self.v(*v)?])?,
                    _ => unreachable!(),
                }
            }
            OOp::IterHere(n, f, v) => {
                let slot = match self.iters.get(n) {
                    Some(s) => *s,
                    None => {
                        let s = b.func.create_stack_slot(ITER_SIZE, 8);
                        self.iters.insert(*n, s);
                        s
                    }
                };
                let rec = b.stack_addr(slot, 0);
                let vv = self.v(*v)?;
                let ps = format!("p{}", letter(self.ty(*v)));
                self.rt(b, f, &ps, letter(dty), &[rec, vv])?
            }
            // a regular expression method with the pattern's own matcher (`+x`, rx_direct: lir_opt.rs `emit`; rt/tsn2_cold.h
            // tsn2p_rx_*): the pattern's descriptor rx_<h> (glue data) and its one-byte matcher rx8_<h> (in a unit of <obj>.rx)
            OOp::CallNativeS(n, f, o, k, args) if f.contains("+x") && args.iter().all(|&a| self.ty(a) == LTy::V) && self.ty(*o) == LTy::V => {
                let (f, x) = f.split_once("+x").unwrap();
                let (g, c, h) = (i64::from(x.starts_with('g')), if x.starts_with('c') { "_c" } else { "" }, &x[1..]);
                let (f, u) = match f.strip_suffix("+u") {
                    Some(f) => (f, 1i64),
                    None => (f, 0),
                };
                let mut av = vec![self.v(*o)?, self.key(b, *k), self.ic(b, "pic", *n)];
                for a in args {
                    av.push(self.v(*a)?);
                }
                let rx = self.glue_addr(b, &format!("rx_{h}"), 0);
                let m8 = self.import_fn(&format!("rx8_{h}"), Signature::new(&[Type::I64, Type::I32, Type::I32, Type::I64], &[Type::I32]));
                let m8 = b.symbol_addr(Symbol::Func(m8), 0);
                av.extend([rx, m8]);
                let (name, ps) = match (f, args.len()) {
                    ("tsn2_rep_test0", 1) => ("tsn2p_rxd_test".to_string(), "vppvpp"),
                    ("tsn2_rep_exec", 1) => (format!("tsn2p_rxd_exec{c}"), "vppvpp"),
                    ("tsn2_strp_match", 1) => {
                        av.extend([b.iconst(Type::I32, u), b.iconst(Type::I32, 0)]);
                        (format!("tsn2p_rxd_match{c}"), "vppvppii")
                    }
                    (_, 2) => {
                        let Some(fs) = rt_sym(f) else { return no(format!("rt:{f}")) };
                        let nat = self.import_fn(&fs, sig_of("pvip", 'v'));
                        av.insert(0, b.symbol_addr(Symbol::Func(nat), 0));
                        av.extend([b.iconst(Type::I32, g), b.iconst(Type::I32, u), b.iconst(Type::I32, 0)]);
                        ("tsn2p_rxd_replace".to_string(), "pvppvvppiii")
                    }
                    _ => return self.thunk(b, op, dst),
                };
                self.rt(b, &name, ps, letter(dty), &av)?
            }
            // (lir_opt.rs `emit`: charCodeAt on a receiver that may be a string; a collection method)
            OOp::CallNativeS(n, f, o, k, args) if (*f == "tsn2_strp_charcodeat" && args.len() == 1) || f.starts_with("tsn2_collm_") => {
                let name = if *f == "tsn2_strp_charcodeat" { "tsn2p_cca_maybe".to_string() } else { format!("tsn2p_cm_{}", &f[11..]) };
                let mut av = vec![self.v(*o)?, self.key(b, *k), self.ic(b, "pic", *n)];
                let mut ps = "vpp".to_string();
                for a in args {
                    av.push(self.v(*a)?);
                    ps.push(letter(self.ty(*a)));
                }
                self.rt(b, &name, &ps, letter(dty), &av)?
            }
            OOp::CallNativeS(n, f, o, k, args) if *f != "tsn2_strp_charcodeat" && !f.starts_with("tsn2_collm_") && !f.contains("+x") => {
                let (f, h) = match f.strip_suffix("+u") {
                    Some(f) => (f, "stru".to_string()),
                    None => (*f, super::super::lir_opt::native_test(f)["tsn2_is".len()..].trim_end_matches('0').to_string()),
                };
                let Some(fs) = rt_sym(f) else { return no(format!("rt:{f}")) };
                let fid = self.import_fn(&fs, sig_of("pvip", 'v'));
                let fp = b.symbol_addr(Symbol::Func(fid), 0);
                let ov = self.v(*o)?;
                let kp = self.key(b, *k);
                let pic = self.ic(b, "pic", *n);
                let c = b.iconst(Type::I32, args.len() as i64);
                let a = if args.is_empty() { b.iconst(Type::I64, 0) } else { self.argv(b, args)? };
                self.rt(b, &format!("tsn2p_ns_{h}"), "pvppip", 'v', &[fp, ov, kp, pic, c, a])?
            }

            o => self.thunk(b, o, dst)?,
        })
    }

    /// A literal made from its tables (lir_lit.rs `emit`): tsn2_lit_tree(nn, nodes, vals, strs, hcs, gens)
    fn lit_tree(&mut self, b: &mut FunctionBuilder, t: &super::super::lir_lit::Tree) -> R<Value> {
        use super::super::lir_lit::PartVal;
        let p = super::super::lir_lit::parts(t);
        let mut vb = Vec::with_capacity(8 * (p.vals.len() + 1));
        for v in &p.vals {
            let x = match v {
                PartVal::Num(x) => *x,
                PartVal::Str(i) => 0x7FF6u64 << 48 | *i as u64,
                PartVal::Node(j) => 0x7FF5u64 << 48 | *j as u64,
                PartVal::Bool(true) => TRUE as u64,
                PartVal::Bool(false) => FALSE as u64,
                PartVal::Undef => UNDEF as u64,
                PartVal::Null => NULL as u64,
            };
            vb.extend_from_slice(&x.to_le_bytes());
        }
        vb.extend_from_slice(&0u64.to_le_bytes());
        let lv = self.const_data(vb, vec![], 8);
        let nb: Vec<u8> = p.nodes.iter().flat_map(|(k, n)| k.to_le_bytes().into_iter().chain(n.to_le_bytes())).collect();
        let ln = self.const_data(nb, vec![], 2);
        let ks = |x: &str| format!("ks{}", &kname(x)[1..]);
        let sym = |l: &mut Self, name: String| {
            l.refs.insert(name.clone());
            Some(Symbol::Data(l.m.declare_data(&name, Linkage::Import, DataKind::Writable)))
        };
        let ls = if p.strs.is_empty() {
            None
        } else {
            let xs: Vec<Option<Symbol>> = p.strs.iter().map(|x| sym(self, ks(x))).collect();
            Some(self.ptr_array(&xs))
        };
        let lg = if p.gens.is_empty() {
            None
        } else {
            let mut gs = Vec::new();
            for keys in &p.gens {
                let mut xs: Vec<Option<Symbol>> = keys.iter().map(|x| sym(self, ks(x))).collect();
                xs.push(None);
                gs.push(Some(Symbol::Data(self.ptr_array(&xs))));
            }
            Some(self.ptr_array(&gs))
        };
        // (the shapes' classes: values of the glue's, made at their first use)
        let hcs = if p.shapes.is_empty() {
            b.iconst(Type::I64, 0)
        } else {
            let slot = b.func.create_stack_slot(8 * p.shapes.len() as u32, 8);
            let base = b.stack_addr(slot, 0);
            for (i, sh) in p.shapes.iter().enumerate() {
                let hc = self.shape_hc(b, &sh.cname())?;
                b.store(MemFlags::trusted(), hc, base, 8 * i as i32);
            }
            base
        };
        let nn = b.iconst(Type::I32, p.nodes.len() as i64);
        let lnv = b.symbol_addr(Symbol::Data(ln), 0);
        let lvv = b.symbol_addr(Symbol::Data(lv), 0);
        let lsv = match ls {
            Some(d) => b.symbol_addr(Symbol::Data(d), 0),
            None => b.iconst(Type::I64, 0),
        };
        let lgv = match lg {
            Some(d) => b.symbol_addr(Symbol::Data(d), 0),
            None => b.iconst(Type::I64, 0),
        };
        self.rt(b, "tsn2_lit_tree", "ippppp", 'v', &[nn, lnv, lvv, lsv, hcs, lgv])
    }

    /// A Raw operation's C text (lir_opt.rs, lir_contract.rs) this lowering recognizes: a direct call of a trusted callee
    /// (lir_contract.rs `finish`), a runtime function of a known signature (`$k` operands, integer constants); None: else
    fn raw(&mut self, b: &mut FunctionBuilder, t: &str, xs: &[LVal], dty: LTy) -> R<Option<Value>> {
        // f_<id>(env, $0, TSN2_TRUE, $k...)
        if let Some(h) = t.strip_prefix("f_").or_else(|| t.strip_prefix("(__builtin_expect(tsn2_isobj($1), 1) ? f_"))
            && let Some(Ok(d)) = h.get(..16).map(|h| u64::from_str_radix(h, 16))
        {
            let d = super::super::hir::DeclId(d);
            let maybe = t.starts_with('(');
            let env_f = maybe || h[16..].starts_with("(((TsnFn2");
            let first = if env_f { 2 } else { 1 };
            let a: String = (first..xs.len()).map(|k| format!(", ${k}")).collect();
            let env = if env_f { "((TsnFn2 *)tsn2_o($1))->env" } else { "NULL" };
            let call = format!("f_{:016x}({env}, $0, TSN2_TRUE{a})", d.0);
            let none = if dty == LTy::V { "TSN2_UNDEF" } else { "0" };
            let want = if maybe { format!("(__builtin_expect(tsn2_isobj($1), 1) ? {call} : (tsn2_call($1, $0, 0, NULL), {none}))") } else { call };
            if want != t || xs.len() < first || (maybe && !matches!(dty, LTy::V | LTy::F64 | LTy::I32 | LTy::Bool | LTy::I64)) {
                return Ok(None);
            }
            let this = self.v(xs[0])?;
            let nt = b.iconst(Type::I64, TRUE);
            let ptys: Vec<LTy> = xs[first..].iter().map(|&x| self.ty(x)).collect();
            let mut av = vec![b.iconst(Type::I64, 0), this, nt];
            for &x in &xs[first..] {
                av.push(self.v(x)?);
            }
            if !env_f {
                let sig = self.fn_sig(&ptys, dty);
                let name = fname(d);
                self.refs.insert(name.clone());
                return Ok(self.call(b, &name, sig, &av));
            }
            let fv = self.v(xs[1])?;
            if !maybe {
                let p = self.obj(b, fv);
                av[0] = b.iadd_imm(p, FN_ENV as i64);
                return Ok(Some(self.direct(b, d, &ptys, dty, &av)));
            }
            let (yes, nob, join) = (b.create_block(), b.create_block(), b.create_block());
            let r = b.append_block_param(join, ir_ty(dty));
            let s48 = b_i64(b, 48);
            let top = b.ushr(fv, s48);
            let isobj = b.icmp_imm(IntCC::Eq, top, 0xFFFC);
            b.brif(isobj, yes, &[], nob, &[]);
            b.switch_to_block(yes);
            let p = self.obj(b, fv);
            av[0] = b.iadd_imm(p, FN_ENV as i64);
            let x = self.direct(b, d, &ptys, dty, &av);
            b.jump(join, &[x]);
            b.switch_to_block(nob);
            let z = b.iconst(Type::I32, 0);
            let np = b.iconst(Type::I64, 0);
            self.rt(b, "tsn2_call", "vvip", 'v', &[fv, this, z, np])?;
            let none = match dty {
                LTy::V => b.iconst(Type::I64, UNDEF),
                LTy::F64 => b.f64const(0.0),
                t => b.iconst(ir_ty(t), 0),
            };
            b.jump(join, &[none]);
            b.switch_to_block(join);
            return Ok(Some(r));
        }
        if t == "$0" && xs.len() == 1 && self.ty(xs[0]) == dty {
            return Ok(Some(self.v(xs[0])?));
        }
        // int32 arithmetic (lir_opt.rs: IPred::WAdd, Math.imul, Math.clz32)
        if matches!(t, "tsn2p_wadd($0, $1)" | "tsn2p_wsub($0, $1)") && xs.len() == 2 && xs.iter().all(|&x| self.ty(x) == LTy::I64) && dty == LTy::I32 {
            // (rt/tsn2_bytes.h: an operand TSN2P_W, the wrap marker, gives 0; else the low 32 bits)
            let (x, y) = (self.v(xs[0])?, self.v(xs[1])?);
            let r = if t.contains("wadd") { b.iadd(x, y) } else { b.isub(x, y) };
            let r = b.unary(UnaryOp::Trunc, Type::I32, r);
            let wx = b.icmp_imm(IntCC::Eq, x, 1 << 40);
            let wy = b.icmp_imm(IntCC::Eq, y, 1 << 40);
            let w = b.bor(wx, wy);
            let z = b.iconst(Type::I32, 0);
            return Ok(Some(b.select(w, z, r)));
        }
        if t == "(int32_t)((uint32_t)$0 * (uint32_t)$1)" && xs.len() == 2 && xs.iter().all(|&x| self.ty(x) == LTy::I32) && dty == LTy::I32 {
            let (x, y) = (self.v(xs[0])?, self.v(xs[1])?);
            return Ok(Some(b.imul(x, y)));
        }
        if t == "($0 ? __builtin_clz((uint32_t)$0) : 32)" && xs.len() == 1 && self.ty(xs[0]) == LTy::I32 && dty == LTy::I32 {
            let x = self.v(xs[0])?;
            let c = b.unary(UnaryOp::Clz, Type::I32, x);
            let z = b.icmp_imm(IntCC::Eq, x, 0);
            let k = b.iconst(Type::I32, 32);
            return Ok(Some(b.select(z, k, c)));
        }
        // the integer forms of Math.abs / min / max (lir_opt.rs)
        if matches!(t, "($0 < 0 ? -$0 : $0)" | "($0 < $1 ? $0 : $1)" | "($0 > $1 ? $0 : $1)")
            && xs.len() == if t.contains("$1") { 2 } else { 1 }
            && xs.iter().all(|&x| self.ty(x) == dty)
            && matches!(dty, LTy::I64 | LTy::I32)
        {
            let x = self.v(xs[0])?;
            let (cc, y) = match t {
                "($0 < 0 ? -$0 : $0)" => {
                    let z = b.iconst(ir_ty(dty), 0);
                    let neg = b.isub(z, x);
                    let lt = b.icmp(IntCC::Slt, x, z);
                    return Ok(Some(b.select(lt, neg, x)));
                }
                "($0 < $1 ? $0 : $1)" => (IntCC::Slt, self.v(xs[1])?),
                _ => (IntCC::Sgt, self.v(xs[1])?),
            };
            let c = b.icmp(cc, x, y);
            return Ok(Some(b.select(c, x, y)));
        }
        // [(][!]name($k | integer, ...)[)]
        let (s, paren) = match t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
            Some(x) => (x, true),
            None => (t, false),
        };
        let (s, not) = match s.strip_prefix('!') {
            Some(x) if paren => (x, true),
            _ => (s, false),
        };
        let Some((name, rest)) = s.split_once('(') else { return Ok(None) };
        let Some(inner) = rest.strip_suffix(')') else { return Ok(None) };
        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Ok(None);
        }
        // (the runtime functions Raw texts call, their C signatures)
        const SIGS: &[(&str, &str, char)] = &[
            ("tsn2p_rxc_groups", "vvv", 'v'),
            ("tsn2p_rxc_index", "v", 'v'),
            ("tsn2p_rxc_cap", "vvi", 'v'),
            ("tsn2p_shr_get", "vv", 'v'),
            ("tsn2p_rxc_get", "vvi", 'v'),
            ("tsn2p_strelem_in", "vdv", 'b'),
            ("tsn2p_strelem_is", "vdi", 'b'),
            ("tsn2_keys_count", "v", 'v'),
        ];
        let Some(&(_, ps, ret)) = SIGS.iter().find(|x| x.0 == name) else { return Ok(None) };
        let mut av = Vec::new();
        let mut got = String::new();
        if !inner.is_empty() {
            for a in inner.split(", ") {
                if let Some(k) = a.strip_prefix('$').and_then(|k| k.parse::<usize>().ok()).filter(|&k| k < xs.len()) {
                    av.push(self.v(xs[k])?);
                    got.push(letter(self.ty(xs[k])));
                } else if let Ok(c) = a.parse::<i32>() {
                    av.push(b.iconst(Type::I32, c as i64));
                    got.push('i');
                } else {
                    return Ok(None);
                }
            }
        }
        if got != ps || letter(dty) != ret || (not && ret != 'b') {
            return Ok(None);
        }
        let r = self.rt(b, name, ps, ret, &av)?;
        Ok(Some(if not { b.icmp_imm(IntCC::Eq, r, 0) } else { r }))
    }

    /// An operation this lowering does not do itself: its C (lir_opt.rs `emit`) as a function of the glue unit,
    /// `fxt_<fn>_<dst>(operands)`, called here. Only an expression that names nothing of the C function's own frame
    /// (parameters, env, argument / cell / iteration areas, stack objects, other values, locals) qualifies.
    fn thunk(&mut self, b: &mut FunctionBuilder, op: &super::super::lir_opt::OOp, dst: LVal) -> R<Value> {
        let what = format!("{op:?}").split(['(', ' ', '{']).next().unwrap_or("").to_string();
        if matches!(op, super::super::lir_opt::OOp::TyChk(..)) {
            // (emit_c_exc.rs prints it: a check with its own control flow)
            return no("opt:TyChk");
        }
        let mut xs: Vec<LVal> = Vec::new();
        for x in super::super::lir_opt::operands(op) {
            if !xs.contains(&x) {
                xs.push(x);
            }
        }
        let (f, strs, fr) = (self.f, self.strs, &self.fr);
        let (e, stmt) = super::super::lir_opt::emit(
            op,
            &|v| xs.iter().position(|&x| x == v).map(|i| format!("p{i}")).unwrap_or_else(|| "\u{1}".into()),
            &|_| "\u{1}".into(),
            &|n| site(f, n),
            &|k| kname(&strs.list[k as usize]),
            &|k| strs.list[k as usize].to_string(),
            &|d| fname(d),
            &|v| fr.needs_wb(v),
            &|v| fr.boxed[v as usize],
        );
        self.thunk_c(b, &format!("opt:{what}"), &xs, &e, stmt, dst)
    }

    /// A generic LIR operation (emit_c.rs `expr`) as a C thunk, as `thunk`.
    fn thunk_lop(&mut self, b: &mut FunctionBuilder, i: &super::super::lir::LInst) -> R<Value> {
        let what = format!("op:{}", op_name(&i.op));
        let mut us = Vec::new();
        emit_gc::uses(self.f, &i.op, &mut us);
        let mut xs: Vec<LVal> = Vec::new();
        for x in us {
            if x >= self.f.tys.len() {
                return no(what);
            }
            if !xs.contains(&(x as LVal)) {
                xs.push(x as LVal);
            }
        }
        let names: Vec<String> = (0..self.f.tys.len()).map(|v| xs.iter().position(|&x| x as usize == v).map(|j| format!("p{j}")).unwrap_or_else(|| "\u{1}".into())).collect();
        let saved = std::mem::replace(&mut self.fr.names, names);
        let e = exc::op_expr(self.f, &self.fr, self.strs, i).unwrap_or_else(|| super::expr(self.f, &self.fr, self.strs, &i.op));
        self.fr.names = saved;
        let stmt = matches!(i.op, LOp::StoreMod(..) | LOp::ConsoleLog(_) | LOp::SetIC(..) | LOp::SetElemV(..) | LOp::StoreCell(..));
        self.thunk_c(b, &what, &xs, &e, stmt, i.dst)
    }

    fn thunk_c(&mut self, b: &mut FunctionBuilder, what: &str, xs: &[LVal], e: &str, stmt: bool, dst: LVal) -> R<Value> {
        let f = self.f;
        if !thunkable(e) {
            return no(what.to_string());
        }
        let what = what.to_string();
        let name = format!("fxt_{:016x}_{dst}", f.id.0);
        let ps: Vec<String> = xs.iter().enumerate().map(|(i, &x)| format!("{} p{i}", super::cty(self.ty(x)))).collect();
        let ps = if ps.is_empty() { "void".to_string() } else { ps.join(", ") };
        let body = if stmt { format!("{{ {e}; }}") } else { format!("{{ return {e}; }}") };
        let rty = if stmt { "void" } else { super::cty(f.tys[dst as usize]) };
        self.thunks.push(format!("__attribute__((visibility(\"hidden\"), noinline)) {rty} {name}({ps}) {body}\n"));
        self.thunked.push(what);
        let pt: Vec<Type> = xs.iter().map(|&x| ir_ty(self.ty(x))).collect();
        let rt: Vec<Type> = if stmt { vec![] } else { vec![ir_ty(f.tys[dst as usize])] };
        let mut sig = Signature::new(&pt, &rt);
        for p in sig.params.iter_mut() {
            if p.ty == Type::I8 {
                p.ext = forge_ir::ArgExt::Zext;
            }
        }
        let args: Vec<Value> = xs.iter().map(|&x| self.v(x)).collect::<R<_>>()?;
        let r = self.call(b, &name, sig, &args);
        Ok(r.unwrap_or_else(|| b.iconst(Type::I64, UNDEF)))
    }

    fn vcmp(&mut self, b: &mut FunctionBuilder, op: BinOp, x: LVal, y: LVal) -> R<Value> {
        use BinOp::*;
        if matches!(op, Lt | Gt | Le | Ge | StrictEq | StrictNe)
            && let Some((d, o, swap)) = super::mixed(&self.fr, x, y)
        {
            let (d, o) = (self.v(d)?, self.v(o)?);
            let cmp = |s: &mut Self, b: &mut FunctionBuilder, eq: bool, d_left: bool| -> R<Value> {
                let nm = format!("tsn2_{}_{}", if eq { "le" } else { "lt" }, if d_left { "dv" } else { "vd" });
                if d_left { s.rt(b, &nm, "dv", 'b', &[d, o]) } else { s.rt(b, &nm, "vd", 'b', &[o, d]) }
            };
            return match op {
                Lt => cmp(self, b, false, !swap),
                Le => cmp(self, b, true, !swap),
                Gt => cmp(self, b, false, swap),
                Ge => cmp(self, b, true, swap),
                StrictEq => self.rt(b, "tsn2_seq_dv", "dv", 'b', &[d, o]),
                _ => {
                    let r = self.rt(b, "tsn2_seq_dv", "dv", 'b', &[d, o])?;
                    let one = b.iconst(Type::I8, 1);
                    Ok(b.bxor(r, one))
                }
            };
        }
        if matches!(op, LooseEq | LooseNe) && (self.nullc[x as usize] || self.nullc[y as usize]) {
            let o = self.v(if self.nullc[x as usize] { y } else { x })?;
            let u = b.icmp_imm(IntCC::Eq, o, UNDEF);
            let n = b.icmp_imm(IntCC::Eq, o, NULL);
            let r = b.bor(u, n);
            return Ok(if op == LooseNe {
                let one = b.iconst(Type::I8, 1);
                b.bxor(r, one)
            } else {
                r
            });
        }
        let (x, y) = (self.v(x)?, self.v(y)?);
        let (nm, a, c, neg) = match op {
            Lt => ("tsn2_lt", x, y, false),
            Gt => ("tsn2_lt", y, x, false),
            Le => ("tsn2_le", x, y, false),
            Ge => ("tsn2_le", y, x, false),
            StrictEq => ("tsn2_stricteq", x, y, false),
            StrictNe => ("tsn2_stricteq", x, y, true),
            LooseEq => ("tsn2_looseeq", x, y, false),
            LooseNe => ("tsn2_looseeq", x, y, true),
            _ => return no("vcmp op"),
        };
        let r = self.rt(b, nm, "vv", 'b', &[a, c])?;
        Ok(if neg {
            let one = b.iconst(Type::I8, 1);
            b.bxor(r, one)
        } else {
            r
        })
    }

    /// `name(args...)` with the arguments' representations, the result in the destination's
    fn typed_call(&mut self, b: &mut FunctionBuilder, name: &str, args: &[LVal], dst: LVal) -> R<Value> {
        let letter = |t: LTy| match t {
            LTy::F64 => 'd',
            LTy::Bool => 'b',
            LTy::I32 => 'i',
            LTy::V | LTy::Cell | LTy::I64 => 'v',
        };
        let ps: String = args.iter().map(|a| letter(self.ty(*a))).collect();
        let av = args.iter().map(|a| self.v(*a)).collect::<R<Vec<_>>>()?;
        self.rt(b, name, &ps, letter(self.ty(dst)), &av)
    }

    /// the pending-exception check after an instruction with an exception edge (emit_c_exc.rs `check`)
    fn check(&mut self, b: &mut FunctionBuilder, i: &super::super::lir::LInst) -> R<()> {
        if matches!(i.exc, LExc::None) {
            return Ok(());
        }
        let g = self.import_data_b(b, "tsn2_pend");
        let p = b.load(Type::I8, MemFlags::trusted(), g, 0);
        let out = b.create_block();
        b.set_cold(out);
        let cont = b.create_block();
        b.brif(p, out, &[], cont, &[]);
        b.switch_to_block(out);
        if let Some(l) = self.loc(b, i.src) {
            self.rt(b, "tsn2_at", "p", '_', &[l])?;
        }
        self.leave(b, &i.exc)?;
        b.switch_to_block(cont);
        Ok(())
    }
    /// tsn2p_getm (rt/tsn2_opt.h) inline: entry 0 of the site's cache, an own slot (and with TSN2_GETM_PROTO a prototype's
    /// value of the current epoch); anything else tsn2p_getm_o
    fn getm_inline(&mut self, b: &mut FunctionBuilder, ov: Value, kp: Value, pic: Value) -> R<Value> {
        let join = b.create_block();
        let r = b.append_block_param(join, Type::I64);
        let slow = b.create_block();
        let c = b.load(Type::I64, MemFlags::trusted(), pic, 0);
        let (isobj, p) = Self::object_test(b, ov);
        let nz = b.icmp_imm(IntCC::Ne, c, 0);
        let ok = b.band(isobj, nz);
        let t1 = b.create_block();
        b.brif(ok, t1, &[], slow, &[]);
        b.switch_to_block(t1);
        let p = p.unwrap_or_else(|| self.obj(b, ov));
        let hc = b.load(Type::I64, MemFlags::trusted(), p, 0);
        let e0 = b.load(Type::I64, MemFlags::trusted(), c, 0);
        let same = b.icmp(IntCC::Eq, hc, e0);
        let t2 = b.create_block();
        b.brif(same, t2, &[], slow, &[]);
        b.switch_to_block(t2);
        let off = b.load(Type::I32, MemFlags::trusted(), c, PICE_OFF);
        let pos = b.icmp_imm(IntCC::Sgt, off, 0);
        let own = b.create_block();
        let proto = b.create_block();
        b.brif(pos, own, &[], if getm_proto() { proto } else { slow }, &[]);
        b.switch_to_block(own);
        let o64 = b.unary(UnaryOp::Sext, Type::I64, off);
        let a = b.iadd(p, o64);
        let v = b.load(Type::I64, MemFlags::trusted(), a, 0);
        b.jump(join, &[v]);
        b.switch_to_block(proto);
        if getm_proto() {
            let z = b.icmp_imm(IntCC::Eq, off, 0);
            let t3 = b.create_block();
            b.brif(z, t3, &[], slow, &[]);
            b.switch_to_block(t3);
            let ep = b.load(Type::I64, MemFlags::trusted(), c, PICE_EP);
            let g = self.import_data_b(b, "tsn2_proto_epoch");
            let cur = b.load(Type::I64, MemFlags::trusted(), g, 0);
            let eq = b.icmp(IntCC::Eq, ep, cur);
            let t4 = b.create_block();
            b.brif(eq, t4, &[], slow, &[]);
            b.switch_to_block(t4);
            let pp = b.load(Type::I64, MemFlags::trusted(), c, PICE_P);
            let v = b.load(Type::I64, MemFlags::trusted(), pp, 0);
            b.jump(join, &[v]);
        } else {
            b.trap(1);
        }
        b.switch_to_block(slow);
        let v = self.rt(b, "tsn2p_getm_o", "vpp", 'v', &[ov, kp, pic])?;
        b.jump(join, &[v]);
        b.switch_to_block(join);
        Ok(r)
    }
    /// tsn2p_arr_geti (rt/tsn2_opt.h; no elements kinds) inline: an index below the length, not a hole; else the generic read
    fn arr_geti_inline(&mut self, b: &mut FunctionBuilder, ov: Value, kv: Value) -> R<Value> {
        let join = b.create_block();
        let r = b.append_block_param(join, Type::I64);
        let slow = b.create_block();
        let a = self.obj(b, ov);
        let len = b.load(Type::I32, MemFlags::trusted(), a, ARR_LEN);
        let len = b.unary(UnaryOp::Uext, Type::I64, len);
        let inb = b.icmp(IntCC::Ult, kv, len);
        let t1 = b.create_block();
        b.brif(inb, t1, &[], slow, &[]);
        b.switch_to_block(t1);
        let el = b.load(Type::I64, MemFlags::trusted(), a, ARR_EL);
        let sh = b.iconst(Type::I64, 3);
        let off = b.ishl(kv, sh);
        let at = b.iadd(el, off);
        let v = b.load(Type::I64, MemFlags::trusted(), at, 0);
        let hole = b.icmp_imm(IntCC::Eq, v, HOLE);
        b.brif(hole, slow, &[], join, &[v]);
        b.switch_to_block(slow);
        let kd = b.unary(UnaryOp::SToF, Type::F64, kv);
        let v = self.rt(b, "tsn2p_get_elem_slow", "vd", 'v', &[ov, kd])?;
        b.jump(join, &[v]);
        b.switch_to_block(join);
        Ok(r)
    }
    /// OOp::TyChk (lir_typechk.rs emit): `x` has one of the kinds `tf`, else tsn2_type_fail and the exception edge; the
    /// value in representation `t`
    fn tychk(&mut self, b: &mut FunctionBuilder, i: &super::super::lir::LInst, t: LTy, x: LVal, tf: u8) -> R<Value> {
        use super::super::predict::{P_BIG, P_BOOL, P_NULL, P_NUM, P_STR, P_UNDEF};
        let xv = self.v(x)?;
        let mut ok: Option<Value> = None;
        let mut or = |b: &mut FunctionBuilder, c: Value| ok = Some(match ok { Some(o) => b.binary(BinaryOp::Bor, o, c), None => c });
        let top = |b: &mut FunctionBuilder, tag: u64| {
            let sh = b.iconst(Type::I64, 48);
            let h = b.ushr(xv, sh);
            b.icmp_imm(IntCC::Eq, h, tag as i64)
        };
        if tf & P_NUM != 0 {
            let c = b.icmp_imm(IntCC::Ult, xv, (0xFFF9u64 << 48) as i64);
            or(b, c);
        }
        if tf & P_STR != 0 {
            let c = top(b, 0xFFFB);
            or(b, c);
        }
        if tf & P_BOOL != 0 {
            let c1 = b.icmp_imm(IntCC::Eq, xv, TRUE);
            or(b, c1);
            let c2 = b.icmp_imm(IntCC::Eq, xv, FALSE);
            or(b, c2);
        }
        if tf & P_BIG != 0 {
            let c = top(b, 0xFFFA);
            or(b, c);
        }
        if tf & P_UNDEF != 0 {
            let c = b.icmp_imm(IntCC::Eq, xv, UNDEF);
            or(b, c);
        }
        if tf & P_NULL != 0 {
            let c = b.icmp_imm(IntCC::Eq, xv, NULL);
            or(b, c);
        }
        let Some(ok) = ok else { return no("tychk: no kind") };
        let fail = b.create_block();
        b.set_cold(fail);
        let cont = b.create_block();
        b.brif(ok, cont, &[], fail, &[]);
        b.switch_to_block(fail);
        let loc = match self.loc(b, i.src) {
            Some(l) => l,
            None => b.iconst(Type::I64, 0),
        };
        let tfv = b.iconst(Type::I32, tf as i64);
        self.rt(b, "tsn2_type_fail", "vip", '_', &[xv, tfv, loc])?;
        if matches!(i.exc, LExc::None) {
            b.jump(cont, &[]);
        } else {
            self.leave(b, &i.exc)?;
        }
        b.switch_to_block(cont);
        Ok(match t {
            LTy::V | LTy::Cell => xv,
            LTy::Bool => b.icmp_imm(IntCC::Eq, xv, TRUE),
            _ => self.opt(b, &super::super::lir_opt::OOp::Unbox(t, x), i.dst)?,
        })
    }
    fn import_data_b(&mut self, b: &mut FunctionBuilder, name: &str) -> Value {
        let d = self.m.declare_data(name, Linkage::Import, DataKind::Writable);
        b.symbol_addr(Symbol::Data(d), 0)
    }
    fn leave(&mut self, b: &mut FunctionBuilder, e: &LExc) -> R<()> {
        match e {
            LExc::None => {}
            LExc::Ret => self.ret_undef(b),
            LExc::To(h, args) => {
                let av = args.iter().map(|a| self.v(*a)).collect::<R<Vec<_>>>()?;
                b.jump(self.blocks[*h as usize], &av);
            }
        }
        Ok(())
    }
    /// `return TSN2_UNDEF;` converted to the function's result representation (the caller ignores it: exception pending)
    fn ret_undef(&mut self, b: &mut FunctionBuilder) {
        let r = match self.f.rty {
            LTy::F64 => b.f64const(UNDEF as u64 as f64),
            LTy::Bool => b.iconst(Type::I8, 1),
            LTy::I32 => b.iconst(Type::I32, 0),
            _ => b.iconst(Type::I64, UNDEF),
        };
        b.ret(&[r]);
    }

    fn term(&mut self, b: &mut FunctionBuilder, t: &LTerm) -> R<()> {
        match t {
            LTerm::Jump(t, args) => {
                let av = args.iter().map(|a| self.v(*a)).collect::<R<Vec<_>>>()?;
                b.jump(self.blocks[*t as usize], &av);
            }
            LTerm::Branch(c, t, ta, e, ea) => {
                let c = self.v(*c)?;
                let ta = ta.iter().map(|a| self.v(*a)).collect::<R<Vec<_>>>()?;
                let ea = ea.iter().map(|a| self.v(*a)).collect::<R<Vec<_>>>()?;
                b.brif(c, self.blocks[*t as usize], &ta, self.blocks[*e as usize], &ea);
            }
            LTerm::Return(v) => {
                let v = self.v(*v)?;
                b.ret(&[v]);
            }
            LTerm::Unreachable => b.trap(1),
            LTerm::Throw(v, e, off) => {
                let v = self.v(*v)?;
                if *off == u32::MAX {
                    self.rt(b, "tsn2_rethrow", "v", '_', &[v])?;
                } else {
                    let l = match self.loc(b, *off) {
                        Some(l) => l,
                        None => b.iconst(Type::I64, 0),
                    };
                    self.rt(b, "tsn2_throw", "vp", '_', &[v, l])?;
                }
                match e {
                    LExc::None => b.trap(1),
                    e => self.leave(b, e)?,
                }
            }
            LTerm::Yield(v, r) | LTerm::Await(v, r) => {
                // save the values live at the resume block, the resume point, why; return the operand
                let x = self.v(*v)?;
                let g = self.gs.as_ref().ok_or("suspension outside a resumable body")?;
                let (gf, k, vs) = match g.states.iter().find(|s| s.0 == *r) {
                    Some(s) => (g.gf, s.1, s.2.clone()),
                    None => return no("suspension state"),
                };
                for (y, i) in vs {
                    let yv = self.v(y)?;
                    let off = GF_S + 8 * i as i32;
                    let w = match self.f.tys[y as usize] {
                        LTy::I32 | LTy::I64 => self.i2d(b, yv),
                        // (a bool as a whole word: the collector takes a slot's word for what was last stored there)
                        LTy::Bool => b.unary(UnaryOp::Uext, Type::I64, yv),
                        _ => yv,
                    };
                    b.store(MemFlags::trusted(), w, gf, off);
                }
                let ks = b.iconst(Type::I32, k as i64);
                b.store(MemFlags::trusted(), ks, gf, GF_STATE);
                let why = b.iconst(Type::I32, if matches!(t, LTerm::Await(..)) { 2 } else { 1 });
                b.store(MemFlags::trusted(), why, gf, GF_WHY);
                let x = self.box_as(b, self.ty(*v), x)?;
                b.ret(&[x]);
            }
        }
        Ok(())
    }
}

fn letter(t: LTy) -> char {
    match t {
        LTy::F64 => 'd',
        LTy::Bool => 'b',
        LTy::I32 => 'i',
        LTy::V | LTy::Cell | LTy::I64 => 'v',
    }
}
fn b_i64(b: &mut FunctionBuilder, x: i64) -> Value {
    b.iconst(Type::I64, x)
}
fn b_one(b: &mut FunctionBuilder) -> Value {
    b.iconst(Type::I8, 1)
}
/// CallM keys lir_opt.rs `emit` gives a dedicated runtime entry (not covered here yet)
/// The glue defines no function but main and the modules' static initializers si_<id> (the glue's text so far: the
/// thunks come after; a function definition's head is a line at column 0 with a parameter list that ends in `{`)
// typed arrays (rt/tsn2_bytes.h TsnTA2 / TsnAB2 and the element kinds; checked by the glue's static assertions)
const TA_K_BYTES: i64 = 21;
const TA_AB: i32 = 16;
const TA_OFF: i32 = 24;
const TA_LEN: i32 = 32;
const TA_EK: i32 = 40;
const AB_P: i32 = 16;
const TA_EK_I8: u32 = 0;
const TA_EK_U8: u32 = 1;
const TA_EK_U8C: u32 = 2;
const TA_EK_I16: u32 = 3;
const TA_EK_U16: u32 = 4;
const TA_EK_I32: u32 = 5;
const TA_EK_U32: u32 = 6;
const TA_EK_F32: u32 = 7;
const TA_EK_F64: u32 = 8;
/// the element kinds read and written inline (not the BigInt ones, not a DataView)
fn ta_inline_ek(ek: u32) -> bool {
    ek <= TA_EK_F64
}
/// the generic operators on tagged values `num_op_inline` computes for number operands (emit_c_fast.rs rt_num)
fn num_op(name: &str, argc: usize) -> bool {
    match name {
        "tsn2_sub_v" | "tsn2_mul_v" | "tsn2_div_v" | "tsn2_band_v" | "tsn2_bor_v" | "tsn2_bxor_v" | "tsn2_shl_v" | "tsn2_shr_v" | "tsn2_ushr_v" => argc == 2,
        "tsn2_neg_v" | "tsn2_inc_v" | "tsn2_dec_v" | "tsn2_bitnot_v" | "tsn2_tonumeric" => argc == 1,
        _ => false,
    }
}
/// bytes per element of kind ek (tsn2_ek_size)
fn ta_size(ek: u32) -> i64 {
    [1, 1, 1, 2, 2, 4, 4, 4, 8][ek as usize]
}
/// a DataView read at `a` (rt/tsn2_bytes.h tsn2p_dvli / tsn2p_dvld): an integer kind as int64, a float one as a canonical double
fn dv_load(b: &mut FunctionBuilder, a: Value, ek: u32, little: bool) -> Value {
    let t = match ek {
        TA_EK_I8 | TA_EK_U8 => Type::I8,
        TA_EK_I16 | TA_EK_U16 => Type::I16,
        TA_EK_F64 => Type::I64,
        _ => Type::I32,
    };
    let mut x = b.load(t, MemFlags::trusted().without(MemFlags::ALIGNED), a, 0);
    if !little && t != Type::I8 {
        x = b.unary(UnaryOp::Bswap, t, x);
    }
    match ek {
        TA_EK_F32 | TA_EK_F64 => {
            let d = if ek == TA_EK_F64 {
                b.unary(UnaryOp::Bitcast, Type::F64, x)
            } else {
                let f = b.unary(UnaryOp::Bitcast, Type::F32, x);
                b.unary(UnaryOp::FPromote, Type::F64, f)
            };
            let ok = b.fcmp(FloatCC::Eq, d, d);
            let nan = b.f64const(f64::NAN);
            b.select(ok, d, nan)
        }
        TA_EK_I8 | TA_EK_I16 | TA_EK_I32 => b.unary(UnaryOp::Sext, Type::I64, x),
        _ => b.unary(UnaryOp::Uext, Type::I64, x),
    }
}
/// element of kind ek at `a` as a number (tsn2p_ta_load: a float element canonical, tsn2_canon)
fn ta_load_f64(b: &mut FunctionBuilder, a: Value, ek: u32) -> Value {
    match ek {
        TA_EK_F64 | TA_EK_F32 => {
            let d = if ek == TA_EK_F64 {
                b.load(Type::F64, MemFlags::trusted(), a, 0)
            } else {
                let f = b.load(Type::F32, MemFlags::trusted(), a, 0);
                b.unary(UnaryOp::FPromote, Type::F64, f)
            };
            let ok = b.fcmp(FloatCC::Eq, d, d);
            let nan = b.f64const(f64::NAN);
            b.select(ok, d, nan)
        }
        TA_EK_U32 => {
            let x = b.load(Type::I32, MemFlags::trusted(), a, 0);
            let x = b.unary(UnaryOp::Uext, Type::I64, x);
            b.unary(UnaryOp::SToF, Type::F64, x)
        }
        _ => {
            let x = ta_load_i32(b, a, ek);
            b.unary(UnaryOp::SToF, Type::F64, x)
        }
    }
}
/// element of an integer kind at `a` as int32 (tsn2p_ta_geti32: U32 as its bits)
fn ta_load_i32(b: &mut FunctionBuilder, a: Value, ek: u32) -> Value {
    let (t, signed) = match ek {
        TA_EK_I8 => (Type::I8, true),
        TA_EK_U8 | TA_EK_U8C => (Type::I8, false),
        TA_EK_I16 => (Type::I16, true),
        TA_EK_U16 => (Type::I16, false),
        _ => (Type::I32, true),
    };
    let x = b.load(t, MemFlags::trusted(), a, 0);
    if t == Type::I32 { x } else { b.unary(if signed { UnaryOp::Sext } else { UnaryOp::Uext }, Type::I32, x) }
}
fn glue_cold(o: &str) -> bool {
    o.lines().all(|l| {
        let h = l.split("//").next().unwrap_or(l).trim_end();
        let def = !l.starts_with([' ', '\t', '#']) && h.ends_with('{') && h.contains('(') && !h.contains('=');
        // (a registration run before main, a constructor / destructor: run-once too; a function marked cold, a generic body
        // of a receiver-contract function: as good as)
        !def || h.contains(" si_") || h.contains(" main(") || h.contains("constructor") || h.contains("destructor") || h.contains("__attribute__((cold")
    })
}

fn special_callm(k: &str, n: usize) -> bool {
    matches!((k, n), ("fromCharCode", 1) | ("substring" | "slice", 2) | ("get" | "has" | "delete" | "add", 1) | ("set", 2) | ("charCodeAt", 1) | ("floor" | "ceil" | "round" | "abs" | "trunc" | "sign" | "clz32", 1) | ("max" | "min" | "imul", 2))
        || ["splice", "map"].contains(&k)
}

/// the reachable blocks in reverse postorder (successors: terminator and exception edges)
fn rpo(f: &LFunc) -> Vec<usize> {
    let n = f.blocks.len();
    let succ: Vec<Vec<usize>> = f.blocks.iter().map(|b| super::succs(b).into_iter().map(|(t, _)| t as usize).collect()).collect();
    let (mut seen, mut post, mut stack) = (vec![false; n], Vec::with_capacity(n), vec![(0usize, 0usize)]);
    seen[0] = true;
    while let Some((b, k)) = stack.pop() {
        if k < succ[b].len() {
            stack.push((b, k + 1));
            let t = succ[b][k];
            if !seen[t] {
                seen[t] = true;
                stack.push((t, 0));
            }
        } else {
            post.push(b);
        }
    }
    post.reverse();
    post
}

fn arg_count(op: &LOp) -> usize {
    use super::super::lir_opt::OOp;
    if let LOp::Opt(OOp::Cat(a) | OOp::CallM(_, _, _, a)) = op {
        return a.len();
    }
    match op {
        LOp::ConsoleLog(a) | LOp::Call(_, _, a) | LOp::Construct(_, a, _, _) | LOp::CallMethodIC(_, _, _, a) | LOp::CallMethodElem(_, _, a) | LOp::NewObj(_, _, a) => a.len(),
        LOp::NewArr(a) if a.len() > 2 => a.len(),
        _ => 0,
    }
}

/// Whether C text of an operation stands alone outside its function (`Lower::thunk`): no name of the function's frame.
fn thunkable(e: &str) -> bool {
    if e.contains('\u{1}') {
        return false;
    }
    let b = e.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            // a literal: skip it
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let id = &e[s..i];
            // (a member name: `->env`, `.len`)
            let pre = e[..s].trim_end();
            if pre.ends_with("->") || pre.ends_with('.') {
                continue;
            }
            let num = |p: &str| id.strip_prefix(p).is_some_and(|r| !r.is_empty() && r.bytes().all(|d| d.is_ascii_digit()));
            if matches!(id, "env" | "this_" | "nt_" | "A_" | "C_" | "I_" | "KV_" | "goto" | "return") || num("v") || num("a") || num("l") || num("sk") || num("bt") {
                return false;
            }
            continue;
        }
        i += 1;
    }
    true
}

fn op_name(op: &LOp) -> String {
    format!("{op:?}").split(['(', ' ']).next().unwrap_or("").to_string()
}

fn prof_on() -> bool {
    static M: OnceLock<bool> = OnceLock::new();
    *M.get_or_init(|| std::env::var("TSN_FORGE_PROF").is_ok_and(|v| v == "1"))
}
fn prof_names() -> &'static Mutex<Vec<String>> {
    static S: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}
fn prof_index(name: &str) -> usize {
    let mut v = prof_names().lock().unwrap();
    v.iter().position(|x| x == name).unwrap_or_else(|| {
        v.push(name.to_string());
        v.len() - 1
    })
}
/// the glue's counters and their report (stderr at exit, most calls first)
fn prof_glue() -> String {
    let v = prof_names().lock().unwrap();
    let names: Vec<String> = v.iter().map(|n| format!("\"{n}\"")).collect();
    format!(
        "__attribute__((visibility(\"hidden\"))) uint64_t fxprof[{n}];\nstatic const char *const fxprof_n[{n}] = {{{}}};\n\
static int fxprof_cmp(const void *a, const void *b) {{ uint64_t x = fxprof[*(const int *)a], y = fxprof[*(const int *)b]; return x < y ? 1 : x > y ? -1 : 0; }}\n\
__attribute__((destructor)) static void fxprof_dump(void) {{ static int ix[{n}]; for (int i = 0; i < {n}; i++) ix[i] = i; qsort(ix, {n}, sizeof ix[0], fxprof_cmp);\n\
  for (int i = 0; i < {n} && i < 60 && fxprof[ix[i]]; i++) fprintf(stderr, \"fxprof %12llu %s\\n\", (unsigned long long)fxprof[ix[i]], fxprof_n[ix[i]]); }}\n",
        names.join(", "),
        n = v.len().max(1)
    )
}

/// Inline templates of the hot runtime fast paths (TSN_FORGE_INLINE=0: the runtime's calls instead)
/// [[Call]] entries in Forge (`Lower::entry`; TSN_FORGE_ENTRY=0: all C)
fn entry_on() -> bool {
    std::env::var("TSN_FORGE_ENTRY").map_or(true, |v| v != "0")
}

fn inline_on() -> bool {
    static M: OnceLock<bool> = OnceLock::new();
    *M.get_or_init(|| std::env::var("TSN_FORGE_INLINE").map_or(true, |v| v != "0"))
}
fn rotate_obj_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| triple().starts_with("x86_64"))
}
/// rt/tsn2_opt.h TSN2_GETM_PROTO as lir_opt.rs `prelude` sets it
fn getm_proto() -> bool {
    std::env::var_os("TSN_V2_SPLIT").is_none_or(|d| d.is_empty()) && std::env::var("TSN_V2_GETMP").map_or(true, |v| v != "0")
}

/// What this lowering does not cover at all (whole-function fallback before any work).
fn precheck(f: &LFunc, _strs: &Strings) -> R<()> {
    if exc::Machine::new(f).is_some() && std::env::var("TSN_FORGE_GEN").is_ok_and(|v| v == "0") {
        return no("generator/async");
    }
    if f.rcon.is_some() && !super::rcon_split() {
        return no("rcon (unsplit)");
    }
    // a function whose innermost loops emit_c copies into fast loops (emit_c_fast.rs: loop versioning, bounds and kind
    // checks hoisted) has no such copies in Forge: compiled anyway (the dev build; `tsn build --release` is C), slower in
    // those loops (fflate's dflt 3.7x, htmlparser2 1.5x before the default changed). TSN_FORGE_FASTLOOP=c: such a function
    // stays C unless no loop may run it and no hint says hot (the old rule; the default with the hot units, `hot_on`:
    // there the C is optimized apart, oxipng 17.8 -> 5.2 s); =all: every one stays C; =forge: none.
    let fl = std::env::var("TSN_FORGE_FASTLOOP").unwrap_or_else(|_| if hot_on() { "c".into() } else { String::new() });
    let once_cold = f.once && super::super::heat::hinted(f.id) != Some(super::super::heat::Heat::Hot);
    // A caller can run just once and still contain a long inner loop (also
    // after inlining). Prefer the C copy when it proves a running remainder
    // can use one subtraction. Avoid planning other cold functions here.
    let may_reduce = || f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, LOp::F64Bin(BinOp::Mod, ..)));
    if fl == "all" || (fl == "c" && (!once_cold || may_reduce())) {
        let fr = emit_gc::frame(f);
        let sw = super::switch::Switches::new(f);
        let plan = super::fast::plan(f, &fr, _strs, &sw);
        if !plan.text.is_empty() && (fl == "all" || !once_cold || plan.reduces_remainder) {
            return no("fast loop");
        }
    }
    if super::super::acccount::on() || super::super::acccount::guard_on() || super::super::esccount::on() {
        return no("counting build");
    }
    Ok(())
}

/// The glue unit: the program's C (`link`'s text) without the definitions of the functions Forge compiled, their
/// prototypes `extern`, plus the aliases and words the Forge code names and the layout checks.
pub fn glue(c: &str, p: &mut Program) -> String {
    // the functions the program has (`link` leaves out units nothing references): only those of Forge's go in the object
    let mut defined: FxHashSet<u64> = FxHashSet::default();
    for line in c.lines() {
        if let Some(rest) = line.strip_prefix("TSN2_UFN ")
            && let Some(at) = rest.find(" f_")
            && rest.len() >= at + 20
            && rest.as_bytes()[at + 19] == b'('
            && let Ok(id) = u64::from_str_radix(&rest[at + 3..at + 19], 16)
            && rest.split("//").next().unwrap_or(rest).trim_end().ends_with('{')
        {
            defined.insert(id);
        }
    }
    p.fns.retain(|(id, _)| defined.contains(id));
    // (the units finish in any order: by id, a reproducible object and glue)
    p.fns.sort_by_key(|(id, _)| *id);
    p.done = p.fns.iter().filter(|(_, l)| !l.rcon || l.fwrap).map(|(id, _)| *id).collect();
    p.rdone = p.fns.iter().filter(|(_, l)| l.rcon).map(|(id, _)| *id).collect();
    p.edone = p.fns.iter().filter(|(_, l)| l.entry).map(|(id, _)| *id).collect();
    p.cdone = p.fns.iter().filter(|(_, l)| l.centry).map(|(id, _)| *id).collect();
    let mut o = String::with_capacity(c.len() + 4096);
    // `#define pic<site> pics_<id>[j]` (emit_c_site.rs): an element of the function's cache array
    let mut elems: FxHashMap<&str, (&str, usize)> = FxHashMap::default();
    for line in c.lines() {
        if let Some(rest) = line.strip_prefix("#define pic")
            && let Some((name, e)) = rest.split_once(' ')
            && let Some((base, j)) = e.strip_suffix(']').and_then(|e| e.split_once('['))
            && base.starts_with("pics_")
            && let Ok(j) = j.parse::<usize>()
        {
            elems.insert(&line[8..8 + 3 + name.len()], (base, j));
        }
    }
    // the glue definitions Forge code names (an element: its array): hidden globals, not `static` (`hide`)
    let mut need: FxHashSet<&str> = FxHashSet::default();
    // The per-function sets already own these names. Deduplicate directly in need after resolving aliases.
    for r in p.fns.iter().flat_map(|(_, l)| &l.refs) {
        if r.starts_with("fxw_") || r.starts_with("f_") || r.starts_with("e_") {
            continue; // a word: the tail defines it; a function: TSN2_UFN (below), or Forge's own
        }
        need.insert(elems.get(r.as_str()).map_or(r.as_str(), |(base, _)| *base));
    }
    // the matchers' tables (regex_c.rs: rxt_ / rxl_ / rxr_ <bits>, one line each)
    let rx_on = rx_on();
    let mut rxtab: FxHashMap<&str, &str> = FxHashMap::default();
    if rx_on {
        for line in c.lines() {
            if let Some(rest) = line.strip_prefix("static const ")
                && let Some((_, r)) = rest.split_once(' ')
                && r.starts_with("rx")
                && r.as_bytes().get(3) == Some(&b'_')
                && let Some(name) = r.split('[').next()
            {
                rxtab.insert(name, line);
            }
        }
    }
    let mut matchers = Vec::new();
    let mut rx: Option<(String, String, i32)> = None;
    let mut skip = false;
    for line in c.split_inclusive('\n') {
        // a matcher's definition (to its closing brace): save it for a bucket, an extern prototype in its place
        if let Some((_, t, depth)) = rx.as_mut() {
            t.push_str(line);
            *depth += brace_delta(line);
            if *depth <= 0 {
                let (name, text, _) = rx.take().unwrap();
                matchers.push((name, text));
            }
            continue;
        }
        if rx_on
            && let Some(rest) = line.strip_prefix("static int rx")
            && (rest.starts_with("8_") || rest.starts_with("16_"))
            && line.trim_end().ends_with('{')
            && let Some(name) = line["static int ".len()..].split('(').next()
        {
            let head = &line[..line.rfind('{').unwrap()];
            o.push_str("extern __attribute__((visibility(\"hidden\"))) int ");
            o.push_str(head["static int ".len()..].trim_end());
            o.push_str(";\n");
            rx = Some((name.to_string(), line.to_string(), brace_delta(line)));
            continue;
        }
        if skip {
            if line == "}\n" {
                skip = false;
            }
            continue;
        }
        // the generic body of a receiver-contract function: its prototype extern (hidden), its definition dropped
        if let Some(rest) = line.strip_prefix("static __attribute__((cold, noinline)) ").or_else(|| line.strip_prefix("static ").filter(|r| r.starts_with("TsnV r_")))
            && let Some(at) = rest.find(" r_")
            && let Ok(id) = u64::from_str_radix(&rest[at + 3..(at + 19).min(rest.len())], 16)
            && p.rdone.contains(&id)
            && rest[at + 19..].starts_with('(')
        {
            let head = rest.split("//").next().unwrap_or(rest);
            if head.trim_end().ends_with('{') {
                skip = true;
                // (a resumable body has no prototype before its entry: this definition's place takes one)
                if line.starts_with("static TsnV r_") {
                    o.push_str("extern __attribute__((visibility(\"hidden\"))) ");
                    o.push_str(head.trim_end().trim_end_matches('{').trim_end());
                    o.push_str(";\n");
                }
                continue;
            }
            o.push_str("extern __attribute__((visibility(\"hidden\"))) ");
            o.push_str(rest);
            continue;
        }
        // a [[Call]] / [[Construct]] entry Forge compiled: its prototype extern (hidden), its (one-line) definition dropped
        if let Some(rest) = line.strip_prefix("TSN2_UFN ").or_else(|| line.strip_prefix("extern "))
            && let Some(at) = rest.find("TsnV e_").or_else(|| rest.find("TsnV c_"))
            && let Ok(id) = u64::from_str_radix(&rest[at + 7..(at + 23).min(rest.len())], 16)
            && (if rest.as_bytes()[at + 5] == b'e' { &p.edone } else { &p.cdone }).contains(&id)
            && rest[at + 23..].starts_with("(TsnFn2 *self")
        {
            if !rest.split("//").next().unwrap_or(rest).trim_end().ends_with(';') {
                continue;
            }
            o.push_str("extern __attribute__((visibility(\"hidden\"))) ");
            o.push_str(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("TSN2_UFN ")
            && let Some(at) = rest.find(" f_")
            && let Ok(id) = u64::from_str_radix(&rest[at + 3..(at + 19).min(rest.len())], 16)
            && p.done.contains(&id)
            && rest[at + 19..].starts_with('(')
        {
            let head = rest.split("//").next().unwrap_or(rest);
            if head.trim_end().ends_with('{') {
                // the definition (up to its closing line)
                skip = true;
                continue;
            }
            o.push_str("extern ");
            o.push_str(rest);
            continue;
        }
        // the program's functions: hidden globals (Forge code calls the ones the glue keeps)
        if line == "#define TSN2_UFN static\n" {
            o.push_str("#define TSN2_UFN __attribute__((visibility(\"hidden\")))\n");
            continue;
        }
        if line.starts_with("static ") || line.contains("; static ") {
            hide_line(&mut o, line, &need);
            continue;
        }
        o.push_str(line);
    }
    p.rx = rx_units(matchers, &rxtab);
    o.push_str("\n// ---- --backend=forge glue (src/emit_forge.rs) ----\n#include <stddef.h>\n");
    // no function in the glue but run-once code (main, the modules' static initializers), so
    // tools/forge/forge-cc.sh compiles it at -O0 without LTO (its compile then is mostly the runtime headers)
    if glue_cold(&o) && p.fns.iter().all(|(_, l)| l.thunks.is_empty()) {
        o.push_str("// tsn-forge-glue: cold\n");
    }
    o.push_str("_Static_assert(offsetof(TsnPT2, d) == 32, \"emit_forge.rs PT_D\");\n_Static_assert(sizeof(TsnIter2) == 40, \"emit_forge.rs ITER_SIZE\");\n_Static_assert(offsetof(TsnArr2, len) == 16, \"emit_forge.rs ARR_LEN\");\n_Static_assert(offsetof(TsnObj2, s) == 8, \"emit_forge.rs OBJ_S\");\n_Static_assert(offsetof(TsnFn2, code) == 16 && offsetof(TsnFn2, env) == 64, \"emit_forge.rs FN_CODE / FN_ENV\");\n_Static_assert(offsetof(TsnStr2, len) == 0 && offsetof(TsnStr2, interned) == 5 && offsetof(TsnHC2, kind) == 8 && TSN2_K_FUNC == 1 && TSN2_K_PROXY == 8, \"emit_forge.rs stricteq / tyobj\");\n_Static_assert(offsetof(TsnGFrame2, env) == 8 && offsetof(TsnGFrame2, this_) == 16 && offsetof(TsnGFrame2, state) == 24 && offsetof(TsnGFrame2, why) == 28 && offsetof(TsnGFrame2, s) == 40 && sizeof(TsnSlot2) == 8, \"emit_forge.rs GF_*\");\n_Static_assert(offsetof(TsnArr2, el) == 24 && offsetof(TsnPICE2, p) == 8 && offsetof(TsnPICE2, ep) == 16 && offsetof(TsnPICE2, off) == 24 && offsetof(TsnHC2, kind) == 8 && TSN2_K_ARRAY == 2, \"emit_forge.rs PICE / ARR_EL / HC_KIND\");\n#ifdef TSN2_EK\n#error \"emit_forge.rs arr_geti_inline: no elements kinds\"\n#endif\n#ifdef TSN2_BIGT\n_Static_assert(TSN2_BIGT == 17, \"emit_forge.rs bigint buf\");\n#endif\n#ifdef TSN2_EK_DV\n_Static_assert(offsetof(TsnTA2, ab) == 16 && offsetof(TsnTA2, off) == 24 && offsetof(TsnTA2, len) == 32 && offsetof(TsnTA2, ek) == 40 && offsetof(TsnAB2, p) == 16 && TSN2_K_BYTES == 21 && TSN2_EK_U8C == 2 && TSN2_EK_U32 == 6 && TSN2_EK_F64 == 8, \"emit_forge.rs TA_*\");\n#endif\n");
    let mut bases: Vec<&str> = elems.values().map(|(base, _)| *base).filter(|b| need.contains(b)).collect();
    bases.sort();
    bases.dedup();
    for base in bases {
        let _ = std::fmt::Write::write_fmt(&mut o, format_args!("_Static_assert(sizeof {base}[0] == {PIC_SIZE}, \"emit_forge.rs PIC_SIZE\");\n"));
    }
    let mut words: Vec<u64> = p.fns.iter().flat_map(|(_, l)| l.words.iter().copied()).collect();
    words.sort_unstable();
    words.dedup();
    for w in words {
        let _ = std::fmt::Write::write_fmt(&mut o, format_args!("__attribute__((visibility(\"hidden\"))) const uint32_t fxw_{w:016x} = TSN2_FNWORD(cap_{w:016x}, ln_{w:016x});\n"));
    }
    if prof_on() {
        o.push_str(&prof_glue());
    }
    // the C thunks of operations in Forge functions (Lower::thunk)
    for (_, l) in &p.fns {
        for t in &l.thunks {
            o.push_str(t);
        }
    }
    p.elems = elems.into_iter().map(|(k, (base, j))| (k.to_string(), (base.to_string(), j))).collect();
    // the functions the glue still defines (C's fast loops, what Forge did not take): out, into units of their own
    // (emit_forge_hot.rs); the glue is then run-once code
    p.hot.clear();
    if hot_on()
        && !o.contains("\n// tsn-forge-glue: cold\n")
        && let Some((g, units)) = hot::split(&o, std::thread::available_parallelism().map_or(8, |n| n.get()))
        && glue_cold(&g)
    {
        o = g;
        o.push_str("// tsn-forge-glue: cold\n");
        p.hot = units;
    }
    p.cold.clear();
    if o.contains("\n// tsn-forge-glue: cold\n")
        && let Some((g, units)) = hot::split_cold(&o, std::thread::available_parallelism().map_or(8, |n| n.get()))
    {
        o = g;
        p.cold = units;
    }
    o
}

/// The glue's functions in units of their own (TSN_FORGE_HOT=0: in the glue, optimized with it)
fn hot_on() -> bool {
    std::env::var("TSN_FORGE_HOT").map_or(true, |v| v != "0")
}

/// A line of file-scope declarations (`static …;` at its start or after `; `, several on one line): the `static` of those
/// that declare one of `need` (an identifier before the initializer / body / end) becomes hidden visibility
fn hide_line(o: &mut String, line: &str, need: &FxHashSet<&str>) {
    let mut at = 0;
    while let Some(k) = line[at..].find("static ").map(|k| at + k) {
        let starts = k == 0 || line[..k].ends_with("; ");
        let rest = &line[k + "static ".len()..];
        let head = &rest[..rest.find(['=', ';', '{']).unwrap_or(rest.len())];
        if starts && head.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| need.contains(w)) {
            o.push_str(&line[at..k]);
            o.push_str("__attribute__((visibility(\"hidden\"))) ");
        } else {
            o.push_str(&line[at..k + "static ".len()]);
        }
        at = k + "static ".len();
    }
    o.push_str(&line[at..]);
}

/// `{` minus `}` on a line of C, not counting those in string / character literals and comments
fn brace_delta(line: &str) -> i32 {
    let (mut d, mut q, mut esc) = (0, 0u8, false);
    let b = line.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if q != 0 {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == q {
                q = 0;
            }
            continue;
        }
        match c {
            b'"' | b'\'' => q = c,
            b'/' if b.get(i + 1) == Some(&b'/') => break,
            b'{' => d += 1,
            b'}' => d -= 1,
            _ => {}
        }
    }
    d
}

/// Regular expression matchers apart (TSN_FORGE_RX=0: in the glue)
fn rx_on() -> bool {
    std::env::var("TSN_FORGE_RX").map_or(true, |v| v != "0")
}

/// Pack matchers by their stable pattern hash. A new pattern changes just one
/// bucket. Sorting within it preserves the C content key across unrelated source order changes.
/// Keep both widths together to share the tables they reference.
fn rx_units(matchers: Vec<(String, String)>, tabs: &FxHashMap<&str, &str>) -> Vec<(String, String)> {
    let mut buckets = std::collections::BTreeMap::<u8, Vec<_>>::new();
    for (name, def) in matchers {
        let hash = name.split_once('_').and_then(|(_, h)| u64::from_str_radix(h, 16).ok()).unwrap_or_default();
        // Related patterns can share long prefixes or suffixes of the hash. Mix before taking the high byte.
        let key = (hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8;
        buckets.entry(key).or_default().push((name, def));
    }
    buckets
        .into_iter()
        .map(|(key, mut defs)| {
            defs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            (format!("rx_{key:02x}"), rx_unit(&defs, tabs))
        })
        .collect()
}

/// A unit depends on just its text and tsn2_rxm.h. Emit each referenced table once before the matchers.
fn rx_unit(defs: &[(String, String)], tabs: &FxHashMap<&str, &str>) -> String {
    let mut o = String::from("#include <stdint.h>\n#include <stdbool.h>\n#include <string.h>\n#define TSN2_FN static inline\nextern int *tsn2_rx_stk; extern int tsn2_rx_cap;\nint *tsn2_rx_grow(int need, int *cap);\nbool tsn2_rx_ieq8(const uint8_t *a, const uint8_t *b, int n, int u);\nbool tsn2_rx_ieq16(const uint16_t *a, const uint16_t *b, int n, int u);\n#include \"tsn2_rxm.h\"\n");
    let mut used = std::collections::BTreeSet::new();
    for (_, def) in defs {
        for (i, _) in def.match_indices("rx") {
            let w = &def[i..];
            let end = w.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(w.len());
            let name = &w[..end];
            if (i == 0 || !def.as_bytes()[i - 1].is_ascii_alphanumeric() && def.as_bytes()[i - 1] != b'_') && tabs.contains_key(name) {
                used.insert(name);
            }
        }
    }
    for u in used {
        o.push_str(tabs[u]);
        o.push('\n');
    }
    for (_, def) in defs {
        o.push_str("__attribute__((visibility(\"hidden\"))) ");
        o.push_str(def.strip_prefix("static ").unwrap_or(def));
    }
    o
}

/// A cache element `pic<site>` (a C macro of the glue: `pics_<id>[j]`) is its array's address plus j elements.
fn elems_to_arrays(m: &mut Module, elems: &FxHashMap<String, (String, usize)>) {
    let mut map: FxHashMap<forge_ir::DataId, (forge_ir::DataId, i32)> = FxHashMap::default();
    // declare_data may append a declaration. Visit only the originals and avoid copying every symbol name.
    for i in 0..m.decls.datas.len() {
        if let Some((base, j)) = elems.get(&m.decls.datas[i].name) {
            let b = m.declare_data(base, Linkage::Import, DataKind::Writable);
            map.insert(forge_ir::DataId(i as u32), (b, (j * PIC_SIZE) as i32));
        }
    }
    if map.is_empty() {
        return;
    }
    for f in m.bodies.iter_mut().flatten() {
        for i in f.insts.iter_mut() {
            if let forge_ir::InstData::SymbolAddr { sym: Symbol::Data(d), offset } = i
                && let Some((b, off)) = map.get(d)
            {
                *d = *b;
                *offset += off;
            }
        }
    }
}

/// Hash the ordered modules in a shard without formatting the IR. Forge's digest covers the declarations,
/// SSA numbering and unused entries too. Do not cache a shard if a fingerprint is unavailable.
fn shard_key(mods: &[Module], salt: &str) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let (mut h1, mut h2) = (rustc_hash::FxHasher::default(), std::collections::hash_map::DefaultHasher::new());
    salt.hash(&mut h1);
    salt.hash(&mut h2);
    for m in mods {
        let digest = forge_ir::body_cache::module_digest(m, ())?;
        h1.write(&digest);
        h2.write(&digest);
    }
    Some(format!("{:016x}{:016x}", h1.finish(), h2.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rx_buckets_share_tables_and_isolate_edits() {
        let mut tabs = FxHashMap::default();
        tabs.insert("rxt_a", "static const int rxt_a[] = {7};");
        let matcher = |name: &str| (name.to_owned(), format!("static int {name}(void) {{ return rxt_a[0]; }}\n"));
        let mut defs = vec![matcher("rx8_0001"), matcher("rx16_0001"), matcher("rx8_0000")];
        let units = rx_units(defs.clone(), &tabs);
        assert_eq!(units.len(), 2);
        assert_eq!(units[1].1.matches("static const").count(), 1);
        assert_eq!(units[1].1.matches("visibility").count(), 2);
        defs.reverse();
        assert_eq!(units, rx_units(defs.clone(), &tabs));
        defs.push(matcher("rx16_0000"));
        let edited = rx_units(defs, &tabs);
        assert_ne!(units[0], edited[0]);
        assert_eq!(units[1], edited[1]);
    }

    #[test]
    fn shard_key_covers_module_order_data_and_target() {
        let module = |byte| {
            let mut m = Module::new();
            let id = m.declare_data("item", Linkage::Local, DataKind::Writable);
            m.decls.define_data(id, 1, vec![byte], Vec::new());
            m
        };
        let key = |a, b, salt| shard_key(&[module(a), module(b)], salt).unwrap();
        let k = key(1, 2, "x86");
        assert_eq!(k, key(1, 2, "x86"));
        assert_ne!(k, key(2, 1, "x86"));
        assert_ne!(k, key(1, 3, "x86"));
        assert_ne!(k, key(1, 2, "arm"));
    }
}

/// Merge the lowered functions and compile them: the objects (one, or with TSN_FORGE_SHARDS=<k> the program's functions in
/// k shards by id, each compiled alone and cached by its IR in $TSN_CACHE_DIR/forge-obj: a rebuild after an edit compiles
/// only the shards whose functions changed. Forge's inliner then sees only a shard's callees.)
pub fn object(p: &mut Program) -> Result<Vec<Vec<u8>>, String> {
    // (a call of a function Forge compiled names it as any other: one module after the merge, where Forge's inliner sees
    // the callee)
    let elems = std::mem::take(&mut p.elems);
    let mut fns = std::mem::take(&mut p.fns);
    // (no identical code folding: a function's entry address is its identity, e.g. Function.prototype.toString's source
    // lookup by code pointer, rt/tsn2_fnsrc.h)
    let opts = forge::CompileOptions { triple: triple(), opt_level: forge::OptLevel::O2, verify: true, fold_identical: false, ..Default::default() };
    // (a program of many functions — the ones a rebuild after an edit is slow for — in 16 shards, a smaller one whole: a
    // shard's inliner sees only its callees, bench/closures 18% slower in 16)
    // (at most 256: a shard is a module, a process's worth of parallel compiles)
    let k = std::env::var("TSN_FORGE_SHARDS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(if fns.len() >= 20_000 { 16 } else { 0 }).min(256);
    if k <= 1 {
        for (_, l) in &mut fns {
            elems_to_arrays(&mut l.module, &elems);
        }
        let m = forge_ir::try_merge_modules(fns.into_iter().map(|(_, l)| l.module).collect())?;
        crate::prof::mark("forge: modules merged");
        return forge::compile_module(m, &opts).map(|o| vec![o]).map_err(|e| format!("forge: {}", e.0));
    }
    fns.sort_by_key(|(id, _)| *id);
    let mut shards: Vec<Vec<Module>> = (0..k).map(|_| vec![]).collect();
    for (id, l) in fns {
        shards[(id % k) as usize].push(l.module);
    }
    // the key: the shard's IR, the options, this tsn (its Forge)
    let salt = {
        let exe = std::env::current_exe().ok().and_then(|e| std::fs::metadata(e).ok());
        format!("forge-ir-v1 {:?} {:?} {}", exe.map(|m| (m.len(), m.modified().ok())), opts.triple, env!("CARGO_PKG_VERSION"))
    };
    // (the driver's cache root: an absolute directory of tsn's alone, the objects in forge-obj)
    let dir = crate::driver::cache_dir().join("forge-obj");
    let _ = std::fs::create_dir_all(&dir);
    use rayon::prelude::*;
    let keyed: Vec<_> = shards
        .into_par_iter()
        .map(|mut mods| {
            // Resolve PIC offsets in parallel, before hashing the exact IR that will be compiled.
            for m in &mut mods {
                elems_to_arrays(m, &elems);
            }
            (shard_key(&mods, &salt), mods)
        })
        .collect();
    crate::prof::mark("forge: shards keyed");
    let hits = std::sync::atomic::AtomicUsize::new(0);
    let compile = |mods| {
        let m = forge_ir::try_merge_modules(mods)?;
        forge::compile_module(m, &opts).map_err(|e| format!("forge: {}", e.0))
    };
    let objs: Result<Vec<Vec<u8>>, String> = keyed
        .into_par_iter()
        .enumerate()
        .map(|(i, (key, mods))| {
            let Some(key) = key else { return compile(mods) };
            let path = dir.join(format!("{key}.o"));
            if let Ok(o) = std::fs::read(&path) {
                hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // (used now: kept by the pruning below)
                let _ = std::fs::File::options().append(true).open(&path).and_then(|f| f.set_modified(std::time::SystemTime::now()));
                return Ok(o);
            }
            let o = compile(mods)?;
            // Empty shards can have the same key. Give concurrent writers distinct temporary files.
            let tmp = dir.join(format!("{key}.o.{}{:03}", std::process::id(), i));
            if std::fs::write(&tmp, &o).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
            Ok(o)
        })
        .collect();
    if crate::prof::on() {
        eprintln!("forge: {k} shards, {} cached", hits.into_inner());
    }
    // the cache keeps what a build used in the last week (opencode's shards: 340 MB a build); it removes only its own
    // files, `<key>.o` and a write's `<key>.o.<pid>`
    let ours = |n: &str| {
        let (Some(key), Some(rest)) = (n.get(..32), n.get(32..)) else { return false };
        key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && rest.strip_prefix(".o").is_some_and(|r| r.is_empty() || r.strip_prefix('.').is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
    };
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let week = std::time::Duration::from_secs(7 * 24 * 3600);
        for e in rd.flatten() {
            if e.file_name().to_str().is_some_and(ours)
                && e.file_type().is_ok_and(|t| t.is_file())
                && e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > week) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    objs
}

/// The target: the host's (Linux x86_64 / arm64, macOS arm64), or $TSN_FORGE_TRIPLE (cross builds: tools/forge/forge-cc.sh
/// with TSN_FORGE_CC=aarch64-linux-gnu-gcc).
fn triple() -> String {
    std::env::var("TSN_FORGE_TRIPLE").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "aarch64-apple-darwin"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64-unknown-linux-gnu"
        } else {
            "x86_64-unknown-linux-gnu"
        }
        .into()
    })
}

/// Coverage report ($TSN_FORGE_STATS).
pub fn report(p: &Program) {
    if std::env::var_os("TSN_FORGE_STATS").is_none() {
        return;
    }
    let s = &p.stats;
    eprintln!("forge: {}/{} functions, {}/{} instructions", s.fns_forge, s.fns, s.insts_forge, s.insts);
    let mut why: Vec<_> = s.why.iter().collect();
    why.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (w, n) in why.iter().take(25) {
        eprintln!("  {n:6} {w}");
    }
    let mut th: Vec<_> = s.thunks.iter().collect();
    th.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    if !th.is_empty() {
        eprintln!("forge-thunks: {} instructions: {}", th.iter().map(|t| t.1).sum::<usize>(), th.iter().take(12).map(|(w, n)| format!("{w} {n}")).collect::<Vec<_>>().join(", "));
    }
}
