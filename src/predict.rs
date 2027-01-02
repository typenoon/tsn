//! Predictions (docs/design-v2-ir.md §3.3): whole-program facts about MIR values that LIR specialization may use. Predictions
//! never change MIR; every specialization they enable keeps the generic path (or is a proof).
//!
//! Analyses, all pure functions of the program's MIR (no global state):
//!   1. shape flow: an inclusion-based (Andersen-style) points-to analysis whose abstract objects are allocation sites (object
//!      and array literals, closures, function objects, cells, arrays made by natives) plus `top` (a value made or seen by
//!      code the analysis does not see). Field-sensitive (one node per site and key; one for elements; one for computed keys).
//!      Per-function transfer functions are the summaries; a dependency-tracking worklist re-runs only the functions whose
//!      inputs changed (§0.1 item 5). Values also carry primitive kinds and a coarse number range.
//!   2. escape: a site that reaches code the analysis does not see (an unknown callee, a native without a model) escapes: its
//!      fields may hold anything and may gain keys; an escaped closure may be called with anything.
//!   3. sealed sites: an object-literal site whose objects never gain a key after allocation (no [[Set]] of a key it lacks,
//!      no computed-key write, no escape) keeps its literal's hidden class for life.
//!   4. integer ranges: per function, interval analysis over the number values with branch refinement (dominator tree) and
//!      widening at loop heads; a value proven integral (never -0, never NaN) within int32 is an I32 in LIR, within ±2^53 an I64.
//!   5. intraprocedural escape for scalar replacement: an object literal whose value is only used as the object of
//!      [[Get]]/[[Set]] of its own keys is split into one local per key.
//!
//! The call graph's strongly connected components (from the solved callee sets) order the function summaries that are
//! computed bottom-up (`sccs`), and decide which functions are recursive.
use super::hir::{BinOp, Builtin, DeclId, FnKind, Prim, UnOp};
use super::mir::{self, Const, MTy, Op, Term, ValId};
use crate::pins;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
#[path = "predict_sr.rs"]
mod sr;
#[path = "predict_lib.rs"]
mod lib;
#[path = "predict_inc.rs"]
mod inc;
pub use inc::{Frozen, finish_keep, predict_again, solve_only, update_specialized};
#[path = "predict_modvar.rs"]
mod modvar;
pub(crate) use modvar::first_named;
#[path = "predict_class.rs"]
mod class;
#[path = "predict_census.rs"]
mod census;
#[path = "predict_reach.rs"]
mod reach;
#[path = "predict_roots.rs"]
mod roots;
#[path = "predict_calls.rs"]
mod calls;
#[path = "predict_hot.rs"]
mod hot;
#[path = "predict_natives.rs"]
mod natives;
#[path = "predict_names.rs"]
mod names;
pub use names::conames_on;
#[path = "predict_unused.rs"]
mod unused;
#[path = "predict_ta.rs"]
mod ta;
#[path = "predict_contract.rs"]
pub mod contract;
#[path = "predict_seal.rs"]
pub mod seal;
#[path = "predict_pspec.rs"]
pub mod pspec;
#[path = "predict_rcon.rs"]
pub mod rcon;
#[path = "predict_ro.rs"]
mod ro;
#[path = "predict_integ.rs"]
mod integ;
#[path = "predict_bctor.rs"]
mod bctor;
#[path = "predict_copy.rs"]
mod copy;
#[path = "predict_defprop.rs"]
mod defprop;

// ---------------------------------------------------------------------------------------------------------------------
// options (every optimization can be switched off for A/B: TSN_V2_OPT)

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Opts {
    /// hidden-class predictions for [[Get]]/[[Set]] (proven → slot access, speculated → guard chain)
    pub shapes: bool,
    /// unboxed representations (F64/Bool) for values proven to be numbers/booleans
    pub unbox: bool,
    /// direct calls of proven targets, unboxed parameters and results
    pub calls: bool,
    /// scalar replacement of non-escaping object literals
    pub sr: bool,
    /// integer representations (I32/I64) from range analysis
    pub int: bool,
    /// AGO hints (*.tsn-hints)
    pub hints: bool,
    /// MIR inlining of small proven callees, then predictions again (src/inline.rs)
    pub inline: bool,
    /// elements kinds (rt/tsn2_arr.h): the runtime is compiled with TSN2_EK; arrays of proven numbers store doubles
    pub ek: bool,
    /// elements kinds debug mode (implies ek): every array starts at I32 and takes every transition (TSN2_EK_EAGER)
    pub eager: bool,
    /// module variables only the module init touches live in C locals of the init
    pub modlocal: bool,
    /// `+ - * /` and relational comparisons on proven non-string, non-BigInt primitives are numeric (IPred::NumPrim)
    pub numprim: bool,
    /// object literals of a known shape allocated from their hidden class with the slots stored inline (IPred::NewLit)
    pub alloc: bool,
    /// branch narrowing in the whole-program solve: a number operand read in a block dominated by a taken `x < y` (<=, >,
    /// >=, ===) is narrowed by it, so loop counters keep their bounds across calls and stores (`G::refined`)
    pub narrow: bool,
    /// branch pruning in the whole-program solve: a branch whose condition the solve proves always true or always false
    /// enters one successor only, and a block no taken edge enters is not evaluated (`G::eval`, `branch_truth`)
    pub prune: bool,
    /// constructor functions (`new F`, `F.prototype.m = ...`) as sites: predict_class.rs `fctor_sites`
    pub fctor: bool,
    /// method calls on constructor-function instances / prototypes by their class hierarchy (predict_class.rs `method_cands`)
    pub fcha: bool,
    /// closed world for the built-in prototypes: a write to an unknown receiver changes their facts (`NK::Inh`) only when
    /// an operand may be a built-in prototype (predict_inh.rs `proto_free`); unknown values may be any of them only once
    /// one went somewhere other than straight to a property access (`INH_PROTO`)
    pub closed: bool,
    /// with `closed`: a computed key (`o[k]`, k no constant) never yields a built-in prototype or the global object
    /// (`o["__proto__"]`); the generated code checks it and stops the program otherwise (rt/tsn2_closed.h)
    pub ckeys: bool,
    /// with `closed`: the built-in prototypes, constructors and global objects are sealed at run time (rt/tsn2_closed.h
    /// `tsn2_seal_write`: a write to one stops the program), so their facts (`NK::Inh`) hold except for the keys the program
    /// patches in plain sight (`X.prototype.k = v`, `Object.defineProperty(X.prototype, "k", d)`, `X.k ??= v`: the
    /// exception table, predict_seal.rs) and the fixed list of statics programs write (`Error.stackTraceLimit`, ...)
    pub seal: bool,
    /// named [[Get]]s / method loads without a better prediction go through the prototype-chain inline cache
    /// (IPred::ProtoIC, rt/tsn2_opt.h tsn2p_getm) instead of the own-property IC
    pub pic: bool,
    /// method calls with no proven target: the target the receivers' class hierarchy gives (or the program's only function
    /// of that name) is called directly behind an identity test of the loaded method (IPred::ProtoDirect, predict_names.rs,
    /// predict_class.rs `method_cands`); without: only the name's function, with generic parameters and result
    pub cha: bool,
    /// facts of the closed-world solve used as proofs (REPORT-v2opt round 5 "Proof rules"): guards and loads they make
    /// redundant are not emitted (TSN_V2_CHECK_PROOFS=1 compiles them as assertions)
    pub proofs: bool,
    /// TSN_V2_CHECK_PROOFS=1 (or `checkproofs`): every proof-removed guard is compiled as a run-time assertion (the program
    /// is compiled with TSN2_VERIFY)
    pub check: bool,
    /// captured variables that cannot change once captured are captured by value (src/mir_capval.rs)
    pub capval: bool,
    /// object literals that never escape their frame are allocated on the C stack (src/mir_escape.rs; off by default)
    pub stack: bool,
    /// built-ins the code relies on are pinned (src/pins.rs): global bindings, String.prototype natives and Math's methods
    /// stay known when a write the solve cannot follow would lose them; main marks them and a write that reaches one stops
    /// the program (rt/tsn2_gwatch.h)
    pub pin: bool,
    /// array methods taking a callback (map forEach filter …) on receivers that may be arrays: the lib method is
    /// inlined at the call site behind a comparison of the loaded method with it (IPred::ProtoG)
    pub arrcb: bool,
    /// generator / async function bodies take the predictions too (off: generic code, as before round 8); never scalar
    /// replacement, whose fields are C locals that a suspension does not save
    pub genopt: bool,
    /// String.prototype natives called directly behind a string test when the receiver may be a string (IPred::StrMaybe)
    pub strg: bool,
    /// operations the checker types as BigInt call the BigInt operators, their intermediate results go into buffers of
    /// the C frame (FuncPred::big, src/lir_big.rs)
    pub big: bool,
    /// k-limit of the shape flow (`k=N`): a value or node that may hold more than k allocation sites is Top (its sites
    /// escape), so every fact changes a bounded number of times (docs/design-v2-ir.md §3.3)
    pub k: u8,
    /// a literal passed to a read-only parameter of an escaped function does not escape (predict_ro.rs `ro_program`, REPORT-v2mega)
    pub roparam: bool,
    /// the static methods of a class are the class body's even when the class escaped (`G::cstatic`; a write the solve does not
    /// see stops the program: rt/tsn2_gwatch.h `tsn2_def_method_pin`)
    pub cstatic: bool,
}

impl Opts {
    // `ek` is not in ALL yet: it becomes default once the corpus gives the same results with it, without it and in its
    // eager debug mode (REPORT-v2opt "Elements kinds")
    pub const ALL: Opts = Opts { shapes: true, unbox: true, calls: true, sr: true, int: true, hints: true, inline: true, ek: false, eager: false, modlocal: true, numprim: true, alloc: true, narrow: true, prune: true, fctor: true, fcha: true, closed: true, ckeys: false, seal: true, pic: true, cha: true, proofs: true, check: false, capval: true, stack: false, pin: true, arrcb: true, genopt: true, strg: true, big: true, k: 8, roparam: true, cstatic: true };
    pub const NONE: Opts = Opts { shapes: false, unbox: false, calls: false, sr: false, int: false, hints: false, inline: false, ek: false, eager: false, modlocal: false, numprim: false, alloc: false, narrow: false, prune: false, fctor: false, fcha: false, closed: false, ckeys: false, seal: false, pic: false, cha: false, proofs: false, check: false, capval: false, stack: false, pin: false, arrcb: false, genopt: false, strg: false, big: false, k: 8, roparam: false, cstatic: false };
    /// whether any prediction is used at all (else the whole-program solve is skipped: no facts is always valid)
    pub fn any(&self) -> bool {
        self.shapes || self.unbox || self.calls || self.sr || self.int || self.hints || self.ek
    }
    /// `TSN_V2_OPT`: empty or "all" = everything; "none" = nothing; otherwise a comma list applied to "all" (or to "none" when
    /// it starts with "none"): `-sr,-int` or `none,+shapes`. Names: shapes unbox calls sr int hints inline ek eager.
    pub fn parse(s: &str) -> Result<Opts, String> {
        let mut o = Opts::ALL;
        for (i, t) in s.split(',').map(str::trim).filter(|t| !t.is_empty()).enumerate() {
            match t {
                "all" => o = Opts::ALL,
                "none" | "0" if i == 0 => o = Opts::NONE,
                // no elements kinds (and not their eager mode), whatever the default is
                "noek" => {
                    o.ek = false;
                    o.eager = false;
                }
                _ if t.starts_with("contract=") => {} // predict_contract.rs mode()
                _ if t == "assume" || t.starts_with("assume=") => {} // assume.rs mode()
                _ if t.starts_with("contract_inl=") => {} // predict_contract.rs inline_max()
                _ if t.starts_with("contract_f64=") => {} // types.rs field_trust()
                _ if t.starts_with("pspec=") || t.starts_with("pspec_max=") || t.starts_with("pspec_ratio=") || t.starts_with("pspec_budget=") ||  t.starts_with("pspec_min=") || t.starts_with("pspec_opw=") || t.starts_with("pspec_hot=") || t.starts_with("pspec_tiny=") || t.starts_with("pspec_lc=") || t.starts_with("pspec_lcmin=") || t.starts_with("elemhint=") || t == "pspec_count" || t.starts_with("strelem=") || t.starts_with("tynarrow=") || t.starts_with("retchk=") || t.starts_with("v2int=") => {} // predict_pspec.rs
                _ if t.starts_with("mathinl=") || t.starts_with("mathinl_n=") || t.starts_with("dual=") || t.starts_with("dualk=") || t.starts_with("mathint=") || t.starts_with("wadd=") => {} // predict_pspec.rs mathinl(), dual(), wadd()
                _ if t.starts_with("app=") => {} // emit_c_fast.rs app_on()
                _ if t.starts_with("fslot=") => {} // predict_class.rs finst_slot (`off_by`)
                _ if t.starts_with("slot_kind=") => {}    // predict_class.rs slot_kind_on()
                _ if t.starts_with("falign=") => {}       // heat.rs hot_align()
                _ if t.starts_with("layout_cut=") => {}   // predict_contract.rs old_cut()
                _ if t.starts_with("contract_byname=") => {} // predict_contract.rs by_name()
                _ if t.starts_with("kceil=") => {}         // lir_typechk.rs kceil()
                _ if t == "rcon_count" || t.starts_with("rcon=") || t.starts_with("rcon_count=") || t.starts_with("rcon_min=") || t.starts_with("rcon_budget=") || t.starts_with("contract_fail=") || t.starts_with("contract_two=") || t.starts_with("contract_two_budget=") || t.starts_with("contract_two_dens=") || t.starts_with("contract_two_warm=") || t.starts_with("contract_two_min=") || t.starts_with("rcon_split=") || t.starts_with("generic_cold=") || t.starts_with("contract_two_lib=") || t.starts_with("contract_two_ownloop=") || t.starts_with("contract_two_tier=") => {} // predict_rcon.rs
                _ if t.starts_with("k=") => {
                    o.k = t[2..].parse::<u8>().ok().filter(|&k| k >= 1).ok_or_else(|| format!("v2: TSN_V2_OPT: `{t}`: k must be 1..255"))?;
                }
                _ => {
                    let (on, name) = match t.as_bytes()[0] {
                        b'-' => (false, &t[1..]),
                        b'+' => (true, &t[1..]),
                        _ => (true, t),
                    };
                    let f = match name {
                        "shapes" => &mut o.shapes,
                        "unbox" => &mut o.unbox,
                        "calls" => &mut o.calls,
                        "sr" => &mut o.sr,
                        "int" => &mut o.int,
                        "hints" => &mut o.hints,
                        "inline" => &mut o.inline,
                        "ek" => &mut o.ek,
                        "eager" => &mut o.eager,
                        "modlocal" => &mut o.modlocal,
                        "numprim" => &mut o.numprim,
                        "alloc" => &mut o.alloc,
                        "narrow" => &mut o.narrow,
                        "prune" => &mut o.prune,
                        "fctor" => &mut o.fctor,
                        "fcha" => &mut o.fcha,
                        "closed" => &mut o.closed,
                        "ckeys" => &mut o.ckeys,
                        "seal" => &mut o.seal,
                        "pic" => &mut o.pic,
                        "cha" => &mut o.cha,
                        "proofs" => &mut o.proofs,
                        "checkproofs" => &mut o.check,
                        "capval" => &mut o.capval,
                        "roparam" => &mut o.roparam,
                        "cstatic" => &mut o.cstatic,
                        "stack" => &mut o.stack,
                        "pin" => &mut o.pin,
                        "arrcb" => &mut o.arrcb,
                        "genopt" => &mut o.genopt,
                        "strg" => &mut o.strg,
                        "big" => &mut o.big,
                        _ => return Err(format!("v2: TSN_V2_OPT: unknown optimization `{name}` (shapes unbox calls sr int hints inline ek eager modlocal numprim alloc narrow prune closed ckeys seal pic cha proofs checkproofs capval stack pin arrcb genopt strg big roparam, k=N)")),
                    };
                    *f = on;
                }
            }
        }
        o.ek |= o.eager;
        o.seal &= o.closed;
        // (sealed built-ins make ckeys' assumption unnecessary: reads are always allowed, the facts hold without it; `ckeys`
        // only means something with `-seal`)
        o.ckeys &= o.closed && !o.seal;
        Ok(o)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// number ranges

const I32_MIN: f64 = -2147483648.0;
const I32_MAX: f64 = 2147483647.0;
const U32_MAX: f64 = 4294967295.0;
// Number.MAX_SAFE_INTEGER (2^53 - 1): integer ranges stay within ±MAX_SAFE, so their bounds, computed in doubles, are
// exact or round past the limit (rounding is monotonic and 2^53 is representable): 2^53 + 1 would round to 2^53
// and a range up to 2^53 would claim `i++` stays exact there (cases/perf_02_int_loops)
const MAX_SAFE: f64 = 9007199254740991.0;

/// A set of numbers: when `int`, integers in [lo, hi] (never -0, never NaN); otherwise any double.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub lo: f64,
    pub hi: f64,
    pub int: bool,
}

impl Range {
    pub const ANY: Range = Range { lo: f64::NEG_INFINITY, hi: f64::INFINITY, int: false };
    pub const I32: Range = Range { lo: I32_MIN, hi: I32_MAX, int: true };
    pub const U32: Range = Range { lo: 0.0, hi: U32_MAX, int: true };
    pub fn new(lo: f64, hi: f64) -> Range {
        if lo.is_nan() || hi.is_nan() || lo < -MAX_SAFE || hi > MAX_SAFE || lo > hi {
            Range::ANY
        } else {
            Range { lo, hi, int: true }
        }
    }
    pub fn exact(c: f64) -> Range {
        if c.fract() == 0.0 && !(c == 0.0 && c.is_sign_negative()) && c.abs() <= MAX_SAFE {
            Range { lo: c, hi: c, int: true }
        } else {
            Range::ANY
        }
    }
    pub fn join(a: Range, b: Range) -> Range {
        if a.int && b.int {
            Range { lo: a.lo.min(b.lo), hi: a.hi.max(b.hi), int: true }
        } else {
            Range::ANY
        }
    }
    pub fn is_i32(&self) -> bool {
        self.int && self.lo >= I32_MIN && self.hi <= I32_MAX
    }
    pub fn is_i53(&self) -> bool {
        self.int && self.lo >= -MAX_SAFE && self.hi <= MAX_SAFE
    }
    fn has_zero(&self) -> bool {
        self.lo <= 0.0 && self.hi >= 0.0
    }
    fn has_neg(&self) -> bool {
        self.lo < 0.0
    }
    /// widen to a fixed threshold set (so the global solve terminates)
    fn snap(self) -> Range {
        if !self.int {
            return Range::ANY;
        }
        // (2^40 and 2^48: a product or sum of int32 values stays below MAX_SAFE, so one more `+ i` keeps an integer)
        const P40: f64 = 1099511627776.0;
        const P48: f64 = 281474976710656.0;
        const T: [f64; 13] = [-MAX_SAFE, -P48, -P40, -U32_MAX, I32_MIN, -1.0, 0.0, 1.0, I32_MAX, U32_MAX, P40, P48, MAX_SAFE];
        let lo = T.iter().rev().copied().find(|&t| t <= self.lo);
        let hi = T.iter().copied().find(|&t| t >= self.hi);
        match (lo, hi) {
            (Some(lo), Some(hi)) => Range { lo, hi, int: true },
            _ => Range::ANY,
        }
    }
    /// widen a growing loop value: grown bounds jump to the next threshold
    fn widen(old: Range, new: Range) -> Range {
        if !new.int {
            return Range::ANY;
        }
        const T: [f64; 7] = [-MAX_SAFE, I32_MIN, -1.0, 0.0, I32_MAX, U32_MAX, MAX_SAFE];
        let lo = if new.lo < old.lo { T.iter().rev().copied().find(|&t| t <= new.lo) } else { Some(old.lo) };
        let hi = if new.hi > old.hi { T.iter().copied().find(|&t| t >= new.hi) } else { Some(old.hi) };
        match (lo, hi) {
            (Some(lo), Some(hi)) => Range { lo, hi, int: true },
            _ => Range::ANY,
        }
    }
    fn meet(a: Range, b: Range) -> Range {
        match (a.int, b.int) {
            (true, true) => {
                let r = Range { lo: a.lo.max(b.lo), hi: a.hi.min(b.hi), int: true };
                if r.lo > r.hi { a } else { r } // empty: unreachable; keep a sound value
            }
            (true, false) => a,
            (false, _) => b,
        }
    }
}

/// The range of a number operation's result from its operands' ranges (JS semantics on doubles).
pub fn range_bin(op: BinOp, a: Range, b: Range) -> Range {
    use BinOp::*;
    let both = a.int && b.int;
    match op {
        Add if both => Range::new(a.lo + b.lo, a.hi + b.hi),
        Sub if both => Range::new(a.lo - b.hi, a.hi - b.lo),
        Mul if both => {
            // -0: 0 * negative
            if (a.has_zero() && b.has_neg()) || (b.has_zero() && a.has_neg()) {
                return Range::ANY;
            }
            let p = [a.lo * b.lo, a.lo * b.hi, a.hi * b.lo, a.hi * b.hi];
            Range::new(p.iter().copied().fold(f64::INFINITY, f64::min), p.iter().copied().fold(f64::NEG_INFINITY, f64::max))
        }
        Mod if both && a.lo >= 0.0 && (b.lo > 0.0 || b.hi < 0.0) => {
            let m = b.lo.abs().max(b.hi.abs()) - 1.0;
            Range::new(0.0, a.hi.min(m))
        }
        BitAnd => {
            let nn = |r: Range| r.int && r.lo >= 0.0 && r.hi <= I32_MAX;
            match (nn(a), nn(b)) {
                (true, true) => Range::new(0.0, a.hi.min(b.hi)),
                (true, false) => Range::new(0.0, a.hi),
                (false, true) => Range::new(0.0, b.hi),
                _ => Range::I32,
            }
        }
        BitOr | BitXor | Shl => Range::I32,
        Shr => {
            if a.int && a.lo >= 0.0 && a.hi <= I32_MAX {
                Range::new(0.0, a.hi)
            } else {
                Range::I32
            }
        }
        UShr => {
            if a.int && a.lo >= 0.0 && a.hi <= I32_MAX {
                Range::new(0.0, a.hi)
            } else {
                Range::U32
            }
        }
        _ => Range::ANY,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// abstract values

pub const P_NUM: u8 = 1;
pub const P_BOOL: u8 = 2;
pub const P_STR: u8 = 4;
pub const P_UNDEF: u8 = 8;
pub const P_NULL: u8 = 16;
pub const P_BIG: u8 = 32;
const P_ALL: u8 = 63;
/// (a parameter kind of the specialized clones only, predict_pspec.rs: never in an AV) a number whose value is an int32
pub const P_I32: u8 = 64;

/// An abstract value: primitive kinds (with a number range when it may be a number), allocation sites, or `top` (anything).
#[derive(Clone, Debug, PartialEq)]
pub struct AV {
    pub prim: u8,
    pub num: Range,
    pub objs: Vec<u32>,
    pub top: bool,
    /// it may come from what a .d.ts describes (types.rs, only with type facts on): its type is not checked
    pub ext: bool,
}

impl Default for AV {
    fn default() -> AV {
        AV { prim: 0, num: Range::ANY, objs: Vec::new(), top: false, ext: false }
    }
}

impl AV {
    fn top() -> AV {
        AV { prim: P_ALL, num: Range::ANY, objs: Vec::new(), top: true, ext: false }
    }
    fn prim(p: u8) -> AV {
        AV { prim: p, ..AV::default() }
    }
    fn num(r: Range) -> AV {
        AV { prim: P_NUM, num: r, ..AV::default() }
    }
    fn site(s: u32) -> AV {
        AV { objs: vec![s], ..AV::default() }
    }
    fn is_empty(&self) -> bool {
        self.prim == 0 && self.objs.is_empty() && !self.top
    }
    /// only numbers (and at least possibly one)
    pub fn only_num(&self) -> bool {
        self.prim == P_NUM && self.objs.is_empty() && !self.top
    }
    /// only BigInts (and at least possibly one)
    pub fn only_big(&self) -> bool {
        self.prim == P_BIG && self.objs.is_empty() && !self.top
    }
    pub fn only_bool(&self) -> bool {
        self.prim == P_BOOL && self.objs.is_empty() && !self.top
    }
    /// only these kinds of primitives (an empty fact too)
    fn within(&self, kinds: u8) -> bool {
        self.primitive() && self.prim & !kinds == 0
    }
    /// a type check that is none: a debug build's (the value goes on either way), one of a value that may come from what a
    /// .d.ts describes
    fn unchecked(&self, c: &super::types::TChk) -> bool {
        c.mode.debug() || c.tf == 0 || self.ext || (c.known && self.top)
    }
    /// the fact after a check that throws for any other kind (types.rs); a check that always throws keeps the kinds: the
    /// code after it is not marked unreachable
    fn meet_kinds(&self, kinds: u8) -> AV {
        let prim = if self.is_empty() || self.prim & kinds != 0 { self.prim & kinds } else { kinds };
        AV { prim, num: if self.prim & P_NUM != 0 && !self.top { self.num } else { Range::ANY }, ..AV::default() }
    }
    /// no object, never top: ToPrimitive runs no code
    fn primitive(&self) -> bool {
        self.objs.is_empty() && !self.top
    }
    /// join `o` into self; true if self changed. Number ranges are snapped (finite lattice).
    /// A Top value keeps the sites joined into it (not a change: Top already means anything) so that the store points
    /// (`G::store`) can make them escape — a site that disappears into Top unseen would keep its proven facts.
    fn join(&mut self, o: &AV) -> bool {
        let mut ch = o.ext && !self.ext;
        self.ext |= o.ext;
        if o.top && !self.top {
            let mut objs = std::mem::take(&mut self.objs);
            *self = AV { ext: self.ext, ..AV::top() };
            union_sites(&mut objs, &o.objs);
            self.objs = objs;
            return true;
        }
        if self.top {
            union_sites(&mut self.objs, &o.objs);
            return ch;
        }
        if o.prim & P_NUM != 0 {
            // a single integer stays exact (a constant: `b * 64` must not become `b * [1, 2^31)`); anything wider is snapped.
            // Still a finite lattice: a value leaves its singleton at most once.
            let j = if self.prim & P_NUM != 0 { Range::join(self.num, o.num) } else { o.num };
            let n = if j.int && j.lo == j.hi { j } else { j.snap() };
            if self.prim & P_NUM == 0 || n != self.num {
                self.num = n;
                ch = true;
            }
        }
        if self.prim | o.prim != self.prim {
            self.prim |= o.prim;
            ch = true;
        }
        for &s in &o.objs {
            if let Err(i) = self.objs.binary_search(&s) {
                self.objs.insert(i, s);
                ch = true;
            }
        }
        ch
    }
}

fn union_sites(a: &mut Vec<u32>, b: &[u32]) {
    for &s in b {
        if let Err(i) = a.binary_search(&s) {
            a.insert(i, s);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// predictions handed to LIR (per function; everything LIR reads, so its Debug text is the cache fingerprint)

/// A value's machine representation in LIR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rep {
    V,
    F64,
    Bool,
    I32,
    I64,
    Cell,
}

/// A hidden class the compiler can name: the class every object literal with these keys (and this inline capacity) gets.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Shape {
    pub cap: u32,
    pub keys: Vec<String>,
}

impl Shape {
    /// content-addressed C name of the shape's hidden-class pointer (defined by `link`)
    pub fn cname(&self) -> String {
        let mut h = crate::driver::Fnv::new();
        h.field(&self.cap.to_le_bytes());
        for k in &self.keys {
            h.field(k.as_bytes());
        }
        format!("hcl_{}", &h.hex()[..16])
    }
    pub fn slot(&self, k: &str) -> Option<u32> {
        self.keys.iter().position(|x| x == k).map(|i| i as u32)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum IPred {
    /// a type check (`Op::TypeChk`) whose value is proven to have the type's kinds: no check
    TyProven,
    /// a type check there is none of (`AV::unchecked`)
    TyPass,
    /// [[Get]]/[[Set]] of a key on a receiver proven to be an object of this shape (sealed): the inline slot, no check
    Slot(Shape, u32),
    /// receiver probably has one of these shapes: guard chain, inline cache on a miss
    Guard(Vec<(Shape, u32)>),
    /// receiver proven to be an array (`length`, elements: no kind check)
    Arr,
    /// element access whose receiver is an array or undefined / null (e.g. a captured `const` read through its cell): the
    /// access checks for an array, anything else takes the generic path (which throws for undefined / null)
    ArrMaybe,
    /// call whose target is proven (one function); a method call also loads the function as usual
    Direct(DeclId),
    /// call whose callee is proven this function or a primitive (`arr[i](...)` on an array of one function's closures, an
    /// index out of range gives undefined): the direct entry behind a test that the callee is an object; a primitive throws
    DirectMaybe(DeclId),
    /// call (in a loop) whose callee is unknown but may be closures of this one function (`const eq = typeof f === 'function' ?
    /// f : (a, b) => ...; ... eq(x, y)`): its direct entry when the callee is one of them, else the generic call
    DirectGuard(DeclId),
    /// A short predicate and a forwarding wrapper share a call site. The final budget pass
    /// either changes this to DirectGuard or leaves the generic call in place.
    GuardPredicate(DeclId),
    /// `o.push(x)` on a receiver proven to be an array without an own `push` (the runtime's Array.prototype.push)
    ArrPush,
    /// `o.forEach(cb)` / `o.map(cb)` / `o.filter(cb)` / `o.reduce(cb, init)` on a receiver proven to be an array (never
    /// escaped, not unsealed: no own method, no `constructor`) whose callback is proven one function: a loop calling the
    /// callback's direct entry (the runtime native's iteration, without tsn2_call / argv / boxing)
    ArrIter(DeclId),
    /// elements kinds (`ek`): element access / push on arrays proven to store doubles (every receiver site is an array
    /// literal that never escapes and only ever holds numbers: allocated with double elements, it never leaves them)
    ArrF64,
    /// an array literal of such a site: allocated with double elements
    NewArrF64,
    /// element access on what is probably a typed array of element kind `.0` (predict_ta.rs; a stored value is a number):
    /// checked, else the generic access
    Ta(u32),
    /// `t.length` of a receiver proven to be a typed array with intact `%TypedArray%.prototype.length`
    TaLen,
    /// Ta's read `o[k]` (k an integer) whose every use is an operand of a bitwise operator (predict_pspec.rs `int_charcodes`):
    /// ToInt32 of the element read as an int32 (0 past the end: ToInt32(undefined)), never as a double
    TaI32(u32),
    /// Ta's read `t[k]` of an integer kind (k an integer) whose uses are WAdd operands or bitwise operands (predict_pspec.rs
    /// `wrap_adds`): the element as an integer (I64), past the end TSN2P_W (rt/tsn2_bytes.h tsn2p_ta_getw)
    TaW(u32),
    /// `a + b` / `a - b` whose every use is a bitwise operand and whose operands are int32s or TaW reads (`wrap_adds`):
    /// ToInt32 of the exact sum, computed on integers (I32), never as a double
    WAdd,
    /// scalar-replaced object literal: the object is never materialized
    SrNew,
    /// [[Get]]/[[Set]] of key slot n of a scalar-replaced object
    SrField(u32),
    /// A checked, frame-local aggregate and the only operations that may consume it.
    TempNew(crate::mir_temps::Kind, u32),
    TempSlot(u32),
    TempTest(bool),
    TempLength(u32),
    /// A nullable record flows into a presence test. The merge retains
    /// null/undefined or boxed true. Only certified reads see the locals.
    TempPresent(u32),
    TempRead(ValId, u32),
    /// `a + b`, `a < b` (`<=`, `>`, `>=`) whose operands are proven primitives that are neither strings nor BigInts (numbers,
    /// booleans, undefined, null): the operation is numeric on ToNumber of each operand, which runs no code
    NumPrim,
    /// `s.charCodeAt(i)`: the receiver proven a string, the index a number, String.prototype.charCodeAt intact (NK::Inh):
    /// the code unit read inline as a double (NaN out of range)
    StrCharCode,
    /// StrCharCode whose value only ever meets ToInt32 (operands of `| & ^ << >> >>> ~`, predict_pspec.rs `int_charcodes`):
    /// read as an int32 (0 out of range: ToInt32(NaN)), never as a double
    StrCharCodeI32,
    /// `s[i]`: the receiver proven a string, the key a number: the one-unit string read inline (else the generic [[Get]])
    StrElem,
    /// StrElem whose only uses are `=== "c"` / `!== "c"` with one-unit string constants (predict_pspec.rs `str_elem_eqs`):
    /// never made; each comparison reads the code unit
    StrElemEq,
    /// `"<short constant>".includes(s[i])` of a StrElemEq `s[i]`: the unit searched for in the constant
    StrElemIn,
    /// `s.length` of a value proven a string (an own, non-writable property of every string: nothing can change it); a
    /// [[Set]] stays generic
    StrLen,
    /// `s.k(args)` (predict_natives.rs str_direct): the runtime native named here, called directly
    StrNative(&'static str),
    /// `o.k(args)` whose receiver may be a string (not proven): String.prototype.k's native when `o` is a string at run
    /// time, else the generic method call through the prototype-chain IC (`.0` as StrNative)
    StrMaybe(&'static str),
    /// `o.k(args)` with k a Date.prototype method (predict_natives.rs DATE_DIRECT): its native `.0` when o is a plain Date
    /// at run time (hidden class tsn2_date_root), else the generic method call
    DateMaybe(&'static str),
    /// `o.k(args)` with k a DataView.prototype numeric read method (predict_natives.rs DV_GET): inline read of element
    /// kind `.0` behind a plain-DataView test (`tsn2_isdv0`), else the generic method call
    DvGet(u32),
    /// `Math.k(x)` (predict_natives.rs math_direct): the C function named here on ToNumber of x
    MathFn(&'static str),
    /// a read of a global binding that is pinned (src/pins.rs): the runtime's variable for it, no test
    GPin,
    /// `f(args)` of a pinned global function (`parseInt`, `String`) or `G.k(args)` of a pinned method of a pinned global object
    /// (`Array.isArray`, `Date.now`; predict_natives.rs `global_direct`): the runtime's native named here, called directly
    GNative(&'static str),
    /// the same on an argument of any type: ToNumber may run code and throw
    MathFnV(&'static str),
    /// object literal whose site has this shape (keys in order, `cap` = the literal's key count: tsn2_lit_hc's class): allocated
    /// from the class (tsn2_alloc_obj) with every slot stored before anything else runs
    NewLit(Shape),
    /// read-only, non-identity-observing, non-escaping empty object literal `{}` (src/mir_emptyobj.rs): lowered to the
    /// single GC-rooted immutable empty plain object `tsn2_empty_ro` (no allocation)
    EmptyRo,
    /// `new C(...)` of a base class (predict_class.rs `new_inst`): the instance is allocated with the constructor's
    /// init-prefix keys already in place (hidden class cached per site), then the constructor's direct entry runs on it
    NewInst(DeclId, Vec<String>),
    /// NewInst of a class whose class or prototype site escaped (predict_class.rs `new_inst_g`): the same allocation behind
    /// a runtime test of the prototype chain (tsn2p_new_inst_g)
    NewInstG(DeclId, Vec<String>),
    /// [[Get]] / [[Set]] / DefineField of a key of the instances of a NewInst class (predict_class.rs `inst_slot`): slot
    /// `.1` behind a test of the class's instance hidden class (the one NewInst caches for constructor `.0`); `.2`: the slot
    /// is proven (proof rule (a), `inst_layout_proven`): no test
    InstSlot(DeclId, u32, bool),
    /// `o.k(...)` on a proven array whose `k` is probably the lib method function `.0` (Array.prototype, unchecked):
    /// inline.rs inlines it behind a run-time comparison with the method object (module variable `.1` holds the methods)
    Proto(DeclId, DeclId),
    /// as Proto, for a callback-taking array method (pins.rs ARR_CB) on a receiver that is not proven an array: the
    /// comparison of the loaded method's code with `.0`'s always stays (inline.rs), a mismatch calls what was loaded
    ProtoG(DeclId),
    /// named [[Get]] (or the method load of a call) whose receiver may be an object, with no better prediction: the
    /// prototype-chain inline cache (receiver class + tsn2_proto_epoch → holder slot), a superset of the own-property IC
    ProtoIC,
    /// a method call as ProtoIC, whose target is probably the direct entry of `.0` (the only function the program gives that
    /// name to, predict_names.rs): called directly when the method loaded is that function
    ProtoDirect(DeclId),
    /// ProtoDirect whose `.0` the solve found by the receivers' hierarchy (predict_class.rs `method_cands`) where some
    /// receiver is a constructor function's instance or prototype: the loaded method is `.0` unless the key is still
    /// missing (undefined: the call throws), so inline.rs copies it behind the test as for a direct call's size limits
    ProtoCha(DeclId),
    /// ProtoIC of a named [[Get]] whose object receivers are constructor-function instances / prototypes that never escaped
    /// and have no own property of that key the solve saw (predict_class.rs `proto_held`, opt `fcha`): the value is
    /// probably a prototype's (a method), so the cache's inline test is the prototype entry's (tsn2p_getmp)
    ProtoICP,
    /// Guarded prototype getter entry and the own data key it would read.
    GetterField(DeclId, String),
}

/// A function's hinted clone: when every hinted parameter has one of its hinted kinds (P_* bits; 0 = not checked), the direct
/// entry calls the clone `id` (signature `sig`).
#[derive(Clone, Debug, PartialEq)]
pub struct HintEntry {
    pub id: DeclId,
    pub kinds: Vec<u8>,
    pub sig: Sig,
    /// a declared / inferred-kind clone (predict_pspec.rs), not an AGO hint's: no run counters unless TSN_V2_PSPEC_COUNT
    pub auto: bool,
}

/// A clone to emit: function `orig`'s MIR under id `id` with these predictions.
pub struct HintClone {
    pub orig: DeclId,
    pub id: DeclId,
    pub pred: FuncPred,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sig {
    pub params: Vec<Rep>,
    pub ret: Rep,
}

impl Sig {
    pub fn generic(n: u32) -> Sig {
        Sig { params: vec![Rep::V; n as usize], ret: Rep::V }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FuncPred {
    /// representation of every MIR value (index = ValId)
    pub reps: Vec<Rep>,
    /// per instruction (by its dst)
    pub insts: BTreeMap<ValId, IPred>,
    /// this function's direct-entry signature
    pub sig: Sig,
    /// signatures of the functions this one calls directly
    pub sigs: BTreeMap<DeclId, Sig>,
    /// module variables this function loads or stores that are kept unboxed (initialized before every load, one kind)
    pub mods: BTreeMap<DeclId, Rep>,
    /// module variables whose value at every load is a single proven exact integer constant
    pub const_mods: BTreeMap<DeclId, f64>,
    /// module variables only this function touches, when it is a module init (runs once, not resumable): kept in a C local
    /// of the init (in this representation) instead of the global, so the C compiler can keep them in registers
    pub local_mods: BTreeMap<DeclId, Rep>,
    /// direct callees (proven targets) that can never throw under the predictions (finish: pred_nothrow): no
    /// pending-exception check after calling them
    pub nothrow_calls: std::collections::BTreeSet<DeclId>,
    /// AGO hint: the clone specialized for the hinted parameter kinds (entry check in this function)
    pub hint: Option<HintEntry>,
    /// local ranges (for dumps; LIR reads the reps)
    pub ranges: Vec<Range>,
    /// proof rule (b): [[Get]]s of a method that are pure (receivers are class instances that never escaped, the key is a
    /// data property of a prototype site that never escaped, no getter anywhere on the way): a GetProp whose value is not
    /// used emits nothing; a CallMethod with a proven target (whose function captures nothing) does not load the method
    pub pure_loads: std::collections::BTreeSet<ValId>,
    /// CallMethod instructions with a target proven by the class hierarchy (opt cha) whose receiver may also be undefined /
    /// null, the function capturing nothing: the method load is only the test that throws for such a receiver
    /// (OOp::MethodChkN, where JS loads the method)
    pub null_loads: std::collections::BTreeSet<ValId>,
    /// DefineMethod instructions of static methods the solve took as fixed in a class that escaped (`G::cstatic`): the
    /// definition pins the key (tsn2_def_method_pin)
    pub pins: std::collections::BTreeSet<ValId>,
    /// object literals the solve passed to read-only parameters without escaping them (`ro_div`): under TSN2_VERIFY the
    /// object is marked, and an accessor that runs with it as the receiver stops the program (rt/tsn2_obj.h tsn2v_ro_*)
    pub ro_mark: std::collections::BTreeSet<ValId>,
    /// object literals outside every loop (predict_hot.rs loop_depth 0): allocated by a call (tsn2p_lit_alloc_n), not inline
    /// (the inline allocation and its literal-slack class test are ~20 bytes a site more: pi .text)
    pub lit_far: std::collections::BTreeSet<ValId>,
    /// LoadMethod / CallMethod("charCodeAt") instructions whose receiver the solve proves a string (and, for the call, the
    /// argument a number): the string path of the method cache is emitted inline (it still checks the types at run time)
    pub str_recv: std::collections::BTreeSet<ValId>,
    /// code the solve proves never runs (predict_reach.rs): block → first instruction that never runs (`insts.len()`: the
    /// terminator) — LIR emits a loud trap there and drops the rest; blocks never entered (not emitted); the whole function
    /// (never called, never escaped: its body is one trap)
    pub traps: BTreeMap<u32, u32>,
    pub dead_blocks: std::collections::BTreeSet<u32>,
    pub dead_fn: bool,
    pub inst_cap: Option<u32>,
    /// TSN_V2_CHECK_PROOFS: the code above is kept and reports when it runs
    pub check: bool,
    /// entry contract (predict_contract.rs)
    pub contract: Option<contract::Contract>,
    /// receiver-contract clone (predict_rcon.rs): the entry checks the receivers' layouts and calls the clone
    pub rcon: Option<rcon::Rcon>,
    /// a `this` contract's function without the contract (predict_rcon.rs `generic`): its predictions before the contract's
    /// (instructions, pure loads); the body a failed check runs
    pub ctr_generic: Option<Box<FuncPred>>,
    /// slot kinds (rt/tsn2_kind.h, TSN2_SK_*): of a NewInst, one per init key; of an InstSlot [[Get]] / [[Set]] /
    /// DefineField, the kind of its slot (predict_class.rs `num_fields`)
    pub kinds: BTreeMap<ValId, Vec<u8>>,
    /// object literals / class instances allocated on the C stack (src/mir_escape.rs, TSN_V2_OPT=stack): they never escape
    /// this frame; the value: the buffer's slots
    pub stack: BTreeMap<ValId, u32>,
    /// arithmetic and comparison instructions on BigInts — by the checker's types, a hint, or by the solve — (TSN_V2_OPT=big):
    /// they call the BigInt operators (rt/tsn2_big.h tsn2_big_<op>: two BigInts straight to the operator, anything else
    /// to the generic one), and a result only another such operation reads is built in a buffer of the C frame instead of
    /// the heap (lir.rs `bin`, lir_big.rs)
    pub big: std::collections::BTreeSet<ValId>,
    /// Array.prototype[Symbol.iterator] is intact (no INH_ALL or @@iterator patch): lir.rs `rest_local` may put rest arrays
    /// iterated via stack `IterHere` (`GetIterator`) on the C stack (`TSN_V2_REST_ITER=0` off)
    pub rest_iter: bool,
    /// Recheck adjacent array literals and stack iteration records in final LIR.
    pub iter_literals: bool,
    /// Recheck frame-local Set candidates after specialization (lir_set.rs).
    pub local_sets: bool,
    /// (direct consumer, parameter, getter) facts from lir_getter.rs
    pub getters: std::collections::BTreeSet<(DeclId, usize, DeclId)>,
    /// Minimum dense lengths required by each synchronous reader (decl, parameter).
    pub borrows: BTreeMap<(DeclId, usize), usize>,
    /// Checked at runtime before borrowing a source for a dynamic method call.
    pub borrow_set: Option<DeclId>,
}

impl FuncPred {
    /// No predictions: MIR types only (what LIR did before predictions).
    pub fn none(f: &mir::Func) -> FuncPred {
        let reps = f
            .tys
            .iter()
            .map(|t| match t {
                MTy::F64 => Rep::F64,
                MTy::Bool => Rep::Bool,
                MTy::V => Rep::V,
                MTy::Cell => Rep::Cell,
            })
            .collect();
        FuncPred { reps, insts: BTreeMap::new(), sig: Sig::generic(f.nparams), sigs: BTreeMap::new(), mods: BTreeMap::new(), const_mods: BTreeMap::new(), local_mods: BTreeMap::new(), nothrow_calls: Default::default(), hint: None, ranges: Vec::new(), pure_loads: Default::default(), null_loads: Default::default(), pins: Default::default(), ro_mark: Default::default(), lit_far: Default::default(), str_recv: Default::default(), traps: BTreeMap::new(), dead_blocks: Default::default(), dead_fn: false, inst_cap: None, check: false, contract: None, rcon: None, ctr_generic: None, kinds: BTreeMap::new(), stack: Default::default(), big: Default::default(), rest_iter: false, iter_literals: false, local_sets: false, getters: Default::default(), borrows: Default::default(), borrow_set: None }
    }
    /// what the emission cache keys on besides the MIR: everything LIR specialization reads
    pub fn fingerprint(&self) -> String {
        format!("{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}", self.reps, self.insts, self.sig, self.sigs, self.mods, self.const_mods, self.local_mods, self.nothrow_calls, self.hint, self.pure_loads, self.str_recv, self.pins, self.ro_mark, self.lit_far)
            + &format!("{:?}", self.null_loads)
            + &format!("{:?}{:?}{:?}{:?}{:?}{:?}{:?}", self.traps, self.dead_blocks, self.dead_fn, self.inst_cap, self.check, self.contract, self.stack) + &format!("{:?}", self.big) + &format!("{:?}{:?}{:?}{:?}", self.rcon, self.rest_iter, (self.iter_literals, self.local_sets), (&self.getters, &self.borrows, self.borrow_set))
    }
    /// MIR annotated with the predictions (TSN_V2_DUMP=pred)
    pub fn dump(&self, f: &mir::Func) -> String {
        let mut out = String::new();
        for line in mir::print(f).lines() {
            out.push_str(line);
            let t = line.trim_start();
            if t.starts_with('b') {
                // block parameters
                for part in t.split(|c| c == '(' || c == ',' || c == ')').map(str::trim) {
                    if let Some(v) = part.strip_prefix('v').and_then(|x| x.split(':').next()).and_then(|x| x.parse::<usize>().ok()) {
                        let g = self.ranges.get(v).copied().unwrap_or(Range::ANY);
                        out.push_str(&format!("  ; v{v} {:?}{}", self.reps[v], if g.int { format!(" [{}, {}]", g.lo, g.hi) } else { String::new() }));
                    }
                }
            }
            if let Some(v) = t.strip_prefix('v').and_then(|x| x.split(':').next()).and_then(|x| x.parse::<usize>().ok()) {
                if let Some(r) = self.reps.get(v) {
                    out.push_str(&format!("    ; {r:?}"));
                    if let Some(g) = self.ranges.get(v).filter(|g| g.int) {
                        out.push_str(&format!(" [{}, {}]", g.lo, g.hi));
                    }
                    if let Some(p) = self.insts.get(&(v as ValId)) {
                        out.push_str(&format!(" {p:?}"));
                    }
                }
            }
            out.push('\n');
        }
        out
    }
}

/// Statistics of what the predictions found (TSN_V2_STATS).
#[derive(Default, Debug)]
pub struct Stats {
    pub sites: usize,
    pub escaped: usize,
    pub sealed: usize,
    pub slot: usize,
    pub guard: usize,
    pub generic_prop: usize,
    pub direct: usize,
    pub sr: usize,
    pub i32: usize,
    pub i64: usize,
    pub f64: usize,
    pub unboxed_params: usize,
    pub hints_used: usize,
    pub hints_ignored: usize,
}

pub struct Predictions {
    pub funcs: FxHashMap<DeclId, FuncPred>,
    pub clones: Vec<HintClone>,
    pub stats: Stats,
    /// what happened to each hint (TSN_V2_STATS)
    pub hint_notes: Vec<String>,
    /// the solved calls of what the module inits reach (predict_calls.rs; `predict_keep` only)
    pub calls: FxHashMap<DeclId, Vec<DeclId>>,
    /// the functions a loop may run (predict_hot.rs; `predict_keep` only; None: not known)
    pub repeated: Option<FxHashSet<DeclId>>,
    /// the functions a loop calls directly (depth 2, known targets; predict_hot.rs `loop_callees`; `predict_keep` only)
    pub loop_callees: Option<FxHashSet<DeclId>>,
    /// `NK::Inh(INH_ALL)` non-empty: any key on Object.prototype may be a user-defined accessor (mir_emptyobj.rs)
    pub objproto_acc_all: bool,
    /// keys `k` whose `NK::Inh(ki | INH_ACC_BIT)` is non-empty: may be an accessor on Object.prototype (mir_emptyobj.rs)
    pub objproto_acc_keys: FxHashSet<String>,
    /// %GeneratorPrototype%'s iteration protocol (`next`, `throw`, `return`, `Symbol.iterator`) has no unknown writes or
    /// `INH_ALL` patches (mir_yieldstar.rs)
    pub gen_proto_intact: bool,
    /// receiver-contract clone budget statistics (predict_rcon.rs; reported by `tsn audit`)
    pub rcon_stats: rcon::BudgetStats,
}

// ---------------------------------------------------------------------------------------------------------------------
// sites and nodes

#[derive(Clone, Debug, PartialEq)]
enum SiteKind {
    /// object literal: its shape (keys deduplicated in first-occurrence order) — None when the runtime builds it key by key
    Obj(Option<Shape>, Vec<String>),
    Arr,
    Closure(u32),
    Cell,
    /// the function a `f.bind(this, a, ...)` makes (opt `fctor`; the site of a method call named `bind`, used when the
    /// receiver is a function of the program): `NK::Meta(s, BOUND_FN)` the target, `NK::Meta(s, BOUND_THIS)` the bound
    /// `this`, `NK::Field(s, "#i")` bound argument i. Called: the target with them. Escaped: its nodes escape with it (the
    /// target is then called from code we do not follow, with the bound values known to that code).
    Bound,
    /// `new WeakMap()` (true) / `new WeakSet()` of the built-in global (predict_bctor.rs): `NK::Elem(s)` the values stored
    Weak(bool),
    /// iterator created by `Prim::GetIterator` over clean `SiteKind::Arr` sites: `NK::Elem(s)` holds the source array sites
    ArrIter,
}
const BOUND_FN: u8 = 2;
const BOUND_THIS: u8 = 3;
/// per-index tuple element slots `0..=3` for small fixed `Op::NewArr` sites
const TUP0: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum NK {
    Param(u32, u32),
    This(u32),
    Ret(u32),
    Env(u32, u32),
    Mod(DeclId),
    /// field of a site: (site, interned key index)
    Field(u32, u32),
    Elem(u32),
    /// values written with computed keys
    Dyn(u32),
    Cell(u32),
    /// class links of a site (predict_class.rs: [[Prototype]], parent class)
    Meta(u32, u8),
    /// built-in prototypes (Object.prototype, reached by every object's chain): non-empty when the program may have given
    /// them key `ki` (a [[Set]] / define on an unknown receiver: `Object.prototype.k = v`); `INH_ALL`: any key, also as an
    /// accessor or read-only (a defining built-in reached unknown receivers); `INH_LEAK`: a defining built-in function
    /// (`Object.defineProperty`, …) was read as a value, so an unknown call may be one (`inherited_obj`)
    Inh(u32),
    /// what the objects hold under a private name (the declaration): only `ClassOp::Priv*` of the name reach it
    Priv(DeclId),
}
const INH_ALL: u32 = u32::MAX;
const INH_LEAK: u32 = u32::MAX - 1;
/// some key was given by `Object.defineProperty` with a known key to an unknown target (maybe as an accessor or read-only):
/// that key's `NK::Inh(ki | INH_ACC_BIT)` says which (predict_inh.rs)
const INH_ACC: u32 = u32::MAX - 2;
/// a number key was written to an unknown receiver (`this[i] = v`, also `this[i + x]`): the keys begin or end with a number's
/// text (`num_text`)
const INH_NUM: u32 = u32::MAX - 3;
/// `Object.defineProperty(globalThis, k, d)` with an unknown k: any global name may be redefined (not Object.prototype's keys)
const INH_GLOBAL: u32 = u32::MAX - 4;
/// the Reflect object may be any unknown value: read as a value (not only as `Reflect.k(...)`'s receiver) or by name
const INH_REFLECT: u32 = u32::MAX - 5;
/// a built-in prototype (or a function that returns one) went somewhere other than straight to a property access: any
/// unknown value may be one (predict_inh.rs `proto_free`)
const INH_PROTO: u32 = u32::MAX - 6;
/// the global Object may be any unknown value (read as a value, not only as `Object.k`'s receiver): a computed read
/// `o[k]` may find Object.getPrototypeOf (predict_inh.rs `may_hold_getters`)
const INH_OBJVAL: u32 = u32::MAX - 7;
/// a built-in global object other than the global object (Math, a constructor) may be an unknown value (predict_inh.rs
/// `gval_write`); `INH_GALL`: then some write with a computed key reached an unknown receiver (any own key of them)
const INH_GVAL: u32 = u32::MAX - 8;
const INH_GALL: u32 = u32::MAX - 9;
/// `Object.defineProperty` / `defineProperties` / `setPrototypeOf` / `__proto__` may have modified an unknown or TA/DV instance
pub(super) const INH_DEF_TA: u32 = u32::MAX - 10;
/// a non-numeric computed-key write of a non-primitive value (or `Object.assign`) reached an unknown receiver
pub(super) const INH_TW_OBJ: u32 = u32::MAX - 11;
/// A user may reach a typed array prototype, including through an alias.
/// A later definition can then change inherited length even on fresh views.
pub(super) const INH_TA_PROTO: u32 = u32::MAX - 12;
/// with a key index: that own key of a built-in global object may have been written (`intact`)
const INH_G_BIT: u32 = 1 << 30;
/// with the key index of a global's name (`Math`): any own key of that built-in global object may have been written
/// (a computed-key write or an unknown call with it as an operand; `global_intact`)
const INH_GOBJ_BIT: u32 = 1 << 29;
/// with a key index: that key may be an accessor or read-only there
const INH_ACC_BIT: u32 = 1 << 31;
/// `NK::Inh(k | INH_TW_BIT)`: key k may be written or deleted where the solve does not know the object, or assigned on a class
/// (`G::cstatic` takes no class's static k as fixed then)
const INH_TW_BIT: u32 = 1 << 28;
/// `NK::Inh(k | INH_DEF_BIT)`: key k may have been defined via `Object.defineProperty` on an unknown or TA/DV target
pub(super) const INH_DEF_BIT: u32 = 1 << 27;
/// Built-ins that define or set properties of an argument / receiver they are given (key and value from the caller):
/// on an unknown receiver they may write any key of Object.prototype (`Object.defineProperty(Object.prototype, k, d)`,
/// `Reflect.set`, `Object.assign`, `__defineGetter__`, …).
const DEFINERS: &[&str] = &["defineProperty", "defineProperties", "__defineGetter__", "__defineSetter__", "assign", "set", "setPrototypeOf"];

/// Keys of Object.prototype (ECMA-262 §20.1.3 + Annex B): a key outside this list that an object literal does not have
/// reads as undefined.
const OBJ_PROTO_KEYS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

fn inh_debug_val() -> Option<&'static str> {
    static V: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    V.get_or_init(|| std::env::var("TSN_V2_INH_DEBUG").ok()).as_deref()
}
fn ic_why_on() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("TSN_V2_IC_WHY").is_some())
}
fn cha_why_on() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("TSN_V2_CHA_WHY").is_some())
}
fn bigdbg_on() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("TSN_V2_BIGDBG").is_some())
}
fn primdbg_on() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| std::env::var_os("TSN_V2_PRIMDBG").is_some())
}

/// `TSN_V2_OPT=<name>=off`: a rule turned off for A/B (fslot: predict_class.rs `finst_slot`, REPORT-v2slow §13)
pub(super) fn off_by(name: &str) -> bool {
    static M: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let o = M.get_or_init(|| std::env::var("TSN_V2_OPT").unwrap_or_default());
    o.split(',').any(|t| t.trim().strip_prefix(name).is_some_and(|r| r == "=off"))
}

pub fn is_index_key(k: &str) -> bool {
    !k.is_empty() && k.len() <= 10 && k.bytes().all(|b| b.is_ascii_digit()) && (k.len() == 1 || !k.starts_with('0')) && k.parse::<u64>().is_ok_and(|v| v < 4294967295)
}

struct G<'a> {
    opts: Opts,
    funcs: &'a [mir::Func],
    fidx: FxHashMap<DeclId, u32>,
    sites: Vec<SiteKind>,
    /// (function, value) → site
    site_at: FxHashMap<(u32, ValId), u32>,
    fobj_site: FxHashMap<u32, u32>,
    keys: Vec<String>,
    key_ix: FxHashMap<String, u32>,
    nodes: Vec<AV>,
    node_keys: Vec<NK>,
    nid: FxHashMap<NK, u32>,
    readers: Vec<Vec<u32>>,
    site_nodes: Vec<Vec<u32>>,
    vals: Vec<Vec<AV>>,
    /// per function, per ValId: `(block_idx, inst_idx)` of defining instruction, or `(u32::MAX, 0)` for block params
    def_loc: Vec<Vec<(u32, u32)>>,
    /// per function: cached reverse postorder (`lir::rpo`)
    rpos: Vec<Option<Vec<usize>>>,
    /// lazy whole-program index for `predict_inh.rs` (`mod_stores`, `mod_loads`, `call_directs`)
    inh_idx: std::sync::OnceLock<inh::InhIndex>,
    /// per function, the values nothing reads (`unread_values`): a Top result of one keeps no sites (they would escape for
    /// nothing)
    unread: Vec<Vec<bool>>,
    /// per function: when its rest array is only consumed by BF-A elided arguments primitives, `(rest_vals, positional_arity)`
    args_local: Vec<Option<(FxHashSet<ValId>, u32)>>,
    /// `(fi, dst)` of `this.k` / `exports.k` reads in a CommonJS module's pure entry prefix → prior prefix keys read before it
    fresh_cjs_gets: FxHashMap<(u32, ValId), Vec<String>>,
    /// `(fi, dst)` of `this` / `exports` loads in a CommonJS module's pure entry prefix → fresh `exports` object site
    fresh_cjs_loads: FxHashMap<(u32, ValId), u32>,
    /// per function: `(p0 && p0.<check_key>) ? p0 : { <wrap_key>: p0 }` summary (`cond_wrap_of`), modeled per call site
    cond_wraps: Vec<Option<CondWrap>>,
    /// per `(caller_fi, call_dst)`: wrapper object site allocated by a `CondWrap` call
    cond_wrap_sites: FxHashMap<(u32, ValId), u32>,
    /// constructor-function prototype sites shared as another object's or constructor's prototype
    fproto_shared: FxHashSet<u32>,
    /// per function, the values only tested (predict_ro.rs `test_only`), and whether the GetElem being evaluated is one
    tonly: Vec<Vec<bool>>,
    in_getelem: bool,
    /// literals copied key by key (predict_copy.rs) and the targets: a key they gain later, or their escape, gives the
    /// targets unknown keys
    copied_to: FxHashMap<u32, Vec<u32>>,
    esc: Vec<bool>,
    fn_esc: Vec<bool>,
    unsealed: Vec<bool>,
    /// opt `seal`: the keys whose built-in facts are not assumed (predict_seal.rs `keys`)
    seal_keys: seal::Keys,
    /// per function, per parameter: the keys the function reads of it when reading them is all it does with it (predict_ro.rs `ro_program`)
    ro: Vec<Vec<Option<Vec<String>>>>,
    /// values that are a read-only parameter (predict_ro.rs `Alias`): the kept-out literals leave them with it
    ro_alias: Vec<ro::Alias>,
    /// the keys a number's string may be (`num_text`), and how many of `keys` were looked at (predict_ro.rs `num_read`)
    num_keys: (usize, Vec<u32>),
    /// per function: the parameter every `return` returns (predict_ro.rs `ret_params`; `call_fn` gives the argument back)
    rets: Vec<Option<u32>>,
    /// the constants such a function returns elsewhere (predict_ro.rs `ret_consts`)
    ret_k: Vec<AV>,
    /// every string the program (lib included) names as a value or writes as a key: constants, object literal keys,
    /// keys of `o.k = v` (predict_inh.rs `global_absent`: a global name in none of them is never defined)
    prog_strs: Option<FxHashSet<String>>,
    /// array sites a native moves through the generic buffer (rt tsn2_arr_els_v: fill, reverse, shift and unshift turn
    /// the array into the generic elements kind): never allocated with double elements (`f64_site`)
    ek_gen: FxHashSet<u32>,
    /// literal sites that reached a read-only parameter of an escaped function (`flow`): not escaped themselves, but
    /// whatever their properties hold (and will hold) does
    leak: Vec<bool>,
    /// sites that Object.freeze / seal / preventExtensions may reach (predict_natives.rs `integrity_call`): not escaped, but
    /// no prediction that a write or a new key of theirs succeeds (docs/design-v2-ir.md §3.5, the frozen fact)
    integ: FxHashSet<u32>,
    /// code the solve does not follow may change the integrity of escaped arrays: (function, instruction, how) of the
    /// least place that says so (predict_integ.rs)
    untracked_integ: Option<(u32, ValId, &'static str)>,
    /// per (function, parameter): the sites `flow` kept out of it that way (`predict_inc.rs`: checked again after inlining)
    ro_div: FxHashMap<(u32, u32), Vec<u32>>,
    queue: Vec<u32>,
    queued: Vec<bool>,
    cur: u32,
    /// module variables whose loads may skip "undefined before initialization"
    initialized: FxHashSet<DeclId>,
    /// per (function, Call/CallMethod dst): seen non-closure callees (top / natives)
    escape_stack: Vec<u32>,
    /// the Object.defineProperty being evaluated has a known key (predict_inh.rs `define_known`)
    def_known: bool,
    /// the SetElem being evaluated has a well-known symbol key, by this pseudo key name
    sym_key: Option<String>,
    /// per (function, value): a built-in prototype source's value goes elsewhere than to a property access (predict_inh.rs)
    proto_uses: FxHashMap<(u32, ValId), bool>,
    /// block parameters `proto_src` is following
    proto_depth: u32,
    /// (predict_inh.rs `proto_free` → `gval_write`)
    cur_g: bool,
    cur_gobjs: Vec<u32>,
    /// the write being evaluated is a computed-key [[Set]]: with ckeys the run time stops it on a built-in
    /// global object (rt/tsn2_closed.h `TSN2_CW_GCHK`; predict_inh.rs `gval_write`)
    cur_gw_rt: bool,
    /// per (function, parameter): the constant strings every direct call passes (predict_inh.rs `param_consts`)
    param_strs: FxHashMap<(u32, u32), Option<Vec<String>>>,
    /// dry run of one function with these parameter values (a hinted clone): nothing flows out
    dry: Option<(u32, Vec<AV>)>,
    /// sites made by array literals (Op::NewArr)
    lit_arr: Vec<bool>,
    /// small fixed-length array literals (Op::NewArr with len <= 4): site → literal length
    tup_len: FxHashMap<u32, u8>,
    /// array literal sites mutated after construction (per-index tuple slots no longer valid)
    tup_dirty: FxHashSet<u32>,
    /// the Array.prototype methods written in TypeScript (predict_lib.rs)
    lib: lib::LibTable,
    /// the instruction being evaluated (its value)
    cur_dst: ValId,
    /// per function (computed on its first evaluation): per block, the branch conditions that hold there (`block_refs`)
    brefs: Vec<Option<BlockRefs>>,
    /// per function, computed on the first evaluation of a direct call in it: which values are read (predict_unused.rs)
    used: Vec<Option<Vec<bool>>>,
    /// the block being evaluated
    cur_blk: usize,
    /// (node, function) reader edges already recorded
    reader_set: FxHashSet<(u32, u32)>,
    /// instructions evaluated so far / the budget (docs/design-v2-ir.md §3.3: never a hang)
    work: u64,
    budget: u64,
    /// class, prototype and instance sites (predict_class.rs)
    cls: class::Tab,
    /// facts that grew (a flow node, an escape, an unsealed site): counted in the solve after inlining (`predict_again`)
    grew: u64,
    /// the §11.4 static scan of this solve (predict_contract.rs `scan`), made once by the first function predicted
    ctr_scan: std::sync::OnceLock<contract::Scan>,
    /// the declared `number` fields whose read checks the solve uses (predict_class.rs `num_fields`): their slots get a kind
    /// (rt/tsn2_kind.h); made once by the first function predicted, after the solve
    num_fields: std::sync::OnceLock<FxHashSet<(u64, String)>>,
    /// contracts callers assume for functions (predict_contract.rs `Assume`; the AGO hints fill it, w-v2ago)
    assumed: FxHashMap<u32, contract::Assume>,
}

impl<'a> G<'a> {
    /// elements kinds: an array-literal site whose arrays can be allocated with double elements and never leave them (it
    /// never escapes, so every store into it is seen, and every value stored is a number)
    fn shrink_for_finish(&mut self) {
        self.reader_set = FxHashSet::default();
        self.readers = Vec::new();
        self.brefs = Vec::new();
        self.rpos = Vec::new();
        self.ro = Vec::new();
        self.ro_alias = Vec::new();
        self.tonly = Vec::new();
        self.unread = Vec::new();
        self.inh_idx = std::sync::OnceLock::new();
        self.param_strs = FxHashMap::default();
        self.proto_uses = FxHashMap::default();
    }
    fn f64_site(&self, s: u32) -> bool {
        self.opts.ek
            && self.lit_arr[s as usize]
            && !self.esc[s as usize]
            && !self.ek_gen.contains(&s)
            // an empty node is "nothing known" (e.g. values of a function reached only through dispatch the solve did not
            // resolve), not "no values": only a node of numbers counts (an array never written has no node)
            && self.nid.get(&NK::Elem(s)).is_none_or(|&n| self.nodes[n as usize].only_num())
    }
    fn key(&mut self, k: &str) -> u32 {
        if let Some(&i) = self.key_ix.get(k) {
            return i;
        }
        self.keys.push(k.to_string());
        self.key_ix.insert(k.to_string(), self.keys.len() as u32 - 1);
        self.keys.len() as u32 - 1
    }
    #[inline]
    pub(super) fn def_inst(&self, fi: u32, v: ValId) -> Option<&'a mir::Inst> {
        let &(bi, ii) = self.def_loc.get(fi as usize)?.get(v as usize)?;
        if bi == u32::MAX {
            None
        } else {
            Some(&self.funcs[fi as usize].blocks[bi as usize].insts[ii as usize])
        }
    }
    fn node(&mut self, k: NK) -> u32 {
        if let Some(&n) = self.nid.get(&k) {
            return n;
        }
        let n = self.nodes.len() as u32;
        self.nodes.push(AV::default());
        self.node_keys.push(k);
        self.readers.push(Vec::new());
        self.nid.insert(k, n);
        match k {
            NK::Field(s, _) | NK::Elem(s) | NK::Dyn(s) | NK::Cell(s) | NK::Meta(s, _) => self.site_nodes[s as usize].push(n),
            _ => {}
        }
        self.num_field_made(k); // (predict_ro.rs)
        n
    }
    fn site_of(&self, k: NK) -> Option<u32> {
        match k {
            NK::Field(s, _) | NK::Elem(s) | NK::Dyn(s) | NK::Cell(s) | NK::Meta(s, _) => Some(s),
            _ => None,
        }
    }
    fn enqueue(&mut self, f: u32) {
        if !self.queued[f as usize] {
            self.queued[f as usize] = true;
            self.queue.push(f);
        }
    }
    /// read a node (the current function re-runs when it changes)
    fn read(&mut self, k: NK) -> AV {
        let n = self.node(k);
        let cur = self.cur;
        if self.reader_set.insert((n, cur)) {
            self.readers[n as usize].push(cur);
        }
        let mut v = self.nodes[n as usize].clone();
        if let Some(s) = self.site_of(k) {
            if self.esc[s as usize] && !matches!(self.sites[s as usize], SiteKind::Cell) && !matches!(k, NK::Field(_, ki) if self.cstatic(s, ki)) {
                v.join(&AV::top()); // code we do not see may have written anything
            }
        }
        v
    }
    /// Read flow node `k` without the escaped-site `AV::top()` override, while still registering `self.cur` as a reader.
    /// Sound only when the caller has independently proven unknown writes cannot have mutated `k` (e.g. `esc_ok` for sealed TA/DV).
    fn read_raw(&mut self, k: NK) -> AV {
        let n = self.node(k);
        let cur = self.cur;
        if self.reader_set.insert((n, cur)) {
            self.readers[n as usize].push(cur);
        }
        self.nodes[n as usize].clone()
    }
    fn flow(&mut self, k: NK, v: &AV) {
        if v.is_empty() || self.dry.is_some() {
            return;
        }
        if let NK::Inh(ki) = k
            && self.opts.seal
            && !self.seal_keeps(ki)
        {
            return; // (sealed at run time)
        }
        if let NK::Inh(ki) = k
            && inh_debug_val().is_some()
        {
            self.inh_debug(ki);
        }
        let n = self.node(k);
        let ro_at = match k {
            NK::Param(f, i) => Some((f, i)),
            NK::Env(f, n) => Some((f, self.funcs[f as usize].nparams + n)), // (a by-value slot: predict_ro.rs)
            _ => None,
        };
        // Fast no-op check before cloning `self.nodes[n]`: avoids allocating/cloning `AV` when `v` adds no new facts.
        {
            let cur = &self.nodes[n as usize];
            if cur.top && v.objs.is_empty() && (!v.ext || cur.ext) {
                return;
            }
            if ro_at.is_none()
                && !cur.top
                && !v.top
                && (!v.ext || cur.ext)
                && (v.prim & !cur.prim == 0)
                && (v.prim & P_NUM == 0 || cur.num == v.num || (!cur.num.int && !v.num.int))
                && v.objs.iter().all(|s| cur.objs.binary_search(s).is_ok())
            {
                return;
            }
        }
        let mut t = self.nodes[n as usize].clone();
        let first = t.is_empty();
        // a read-only parameter of an escaped function (unknown callers: Top) keeps the literal sites the program passes it
        // out of Top: they would escape, but the function only reads their keys (all own data properties of the literal,
        // the site sealed), so only what those keys hold escapes (`leak_contents`)
        // (an escaped closure's by-value environment slots are not Top: they keep what its makers capture there)
        // (also a parameter that is Top already, that an unknown value is about to make Top, or that the k-limit is: it
        // becomes Top all the same, and the literals the function only reads stay out; the summaries: predict_ro.rs; a
        // by-value environment slot of a closure likewise, `NK::Env`)
        roots::ro_debug(self, k, &t, v); // (TSN_V2_RODBG)
        let mut vv = None;
        if let Some((f, i)) = ro_at
            && let Some(Some(keys)) = self.ro[f as usize].get(i as usize).cloned()
            && (matches!(k, NK::Param(..)) && self.fn_esc[f as usize] || t.top || v.top || ({
                let mut u = t.objs.clone();
                u.extend(v.objs.iter().copied());
                u.sort_unstable();
                u.dedup();
                u.len() > self.opts.k as usize
            }))
            && self.ro_facts(&keys)
        {
            // (a function that reads no key of it only tests it: any object the solve follows stays out, and nothing it
            // holds is read)
            let reads = keys.iter().any(|k| !k.starts_with('\0') || k == ro::ANY);
            let rkeys = keys.clone();
            let keys0 = keys.clone();
            // (a key the literal lacks reads Object.prototype's: `undefined` when the program defined none there)
            let keys: Vec<(String, bool)> = keys.iter().filter(|k| !k.starts_with('\0')).map(|k| (k.clone(), self.inherited_obj(k).0 == AV::prim(P_UNDEF))).collect();
            // (class instances that only have their own fields read: predict_ro.rs `ro_inst`)
            let insts: Vec<u32> = t.objs.iter().chain(v.objs.iter()).copied().filter(|&s| self.cls.inst.contains(&s)).collect();
            let insts: Vec<u32> = insts.into_iter().filter(|&s| self.ro_inst(s, &rkeys)).collect();
            // (a computed-key read only tested, `ANY_T`: only objects whose accessors the solve would know, literals and
            // class instances whose chain has none, stay out without a named read)
            let quiet: Vec<u32> = if keys0.iter().any(|k| k == ro::ANY_T) {
                t.objs.iter().chain(v.objs.iter()).copied().filter(|&s| self.ro_lit(s).is_some() || self.inst_read_quiet(s)).collect()
            } else {
                t.objs.iter().chain(v.objs.iter()).copied().collect()
            };
            // (arrays whose length alone is read by name: predict_ro.rs `ro_arr`)
            let arrs: Vec<u32> = t.objs.iter().chain(v.objs.iter()).copied().filter(|&s| self.ro_arr(s, &rkeys)).collect();
            let ok = |g: &Self, s: u32| !g.esc[s as usize] && !reads && quiet.contains(&s) || insts.contains(&s) || arrs.contains(&s) || !g.esc[s as usize] && !g.unsealed[s as usize] && g.ro_lit(s).is_some_and(|lk| keys.iter().all(|(k, und)| *und || lk.contains(k)));
            let mut out = Vec::new();
            t.objs.retain(|&s| if ok(self, s) { out.push(s); false } else { true });
            let mut w = v.clone();
            w.objs.retain(|&s| if ok(self, s) { out.push(s); false } else { true });
            if !out.is_empty() {
                w.join(&AV::top()); // (the function sees an unknown value: it only reads it)
            }
            for s in out {
                let d = self.ro_div.entry((f, i)).or_default();
                if !d.contains(&s) {
                    d.push(s);
                }
                if arrs.contains(&s) {
                    if rkeys.iter().any(|k| k == ro::ANY) {
                        self.leak_contents(s);
                    }
                } else if reads && self.cls.inst.contains(&s) {
                    self.leak_inst(s); // (predict_ro.rs)
                } else if reads {
                    self.leak_contents(s);
                }
            }
            vv = Some(w);
        }
        let v = vv.as_ref().unwrap_or(v);
        let was_top = t.top;
        let ch = self.store(&mut t, v);
        if t.top && !was_top {
            roots::top_debug(self, k, v); // (TSN_V2_TOPDBG)
        }
        self.nodes[n as usize] = t;
        if ch {
            self.grew += 1;
            for ri in 0..self.readers[n as usize].len() {
                let r = self.readers[n as usize][ri];
                self.enqueue(r);
            }
            if let (NK::This(f), true) = (k, first) {
                self.enqueue(f);
            }
            let escapes = match k {
                NK::Field(s, ki) => self.esc[s as usize] || self.leak[s as usize] || self.cls.fctor.get(&s).is_some_and(|&(_, _, i)| self.esc[i as usize] && self.keys[ki as usize] == "prototype"),
                NK::Elem(s) | NK::Dyn(s) | NK::Cell(s) => self.esc[s as usize] || self.leak[s as usize],
                // (a bound function's target and `this`)
                NK::Meta(s, BOUND_FN | BOUND_THIS) if matches!(self.sites[s as usize], SiteKind::Bound) => self.esc[s as usize] || self.leak[s as usize],
                NK::Ret(f) => self.fn_esc[f as usize] || self.nid.get(&NK::Env(f, RET_ESC)).is_some_and(|&m| !self.nodes[m as usize].is_empty()),
                _ => false,
            };
            if escapes {
                let v = self.nodes[n as usize].clone();
                self.escape(&v);
            }
        }
    }
    /// Join `v` into a stored fact `t` (a flow node, a value of a function): true if `t` changed. The k-limit: more than k
    /// sites make `t` Top; sites that are absorbed by Top escape (Top only ever holds escaped sites), so a fact changes
    /// a bounded number of times (prim bits, snapped ranges, at most k sites, Top).
    fn store(&mut self, t: &mut AV, v: &AV) -> bool {
        let mut ch = t.join(v);
        if !t.top && t.objs.len() > self.opts.k as usize {
            let objs = std::mem::take(&mut t.objs);
            *t = AV::top();
            t.objs = objs;
            ch = true;
        }
        if t.top && !t.objs.is_empty() {
            let objs = std::mem::take(&mut t.objs);
            self.escape(&AV { objs, ..AV::default() });
        }
        ch
    }
    /// site `s` may gain keys after allocation
    fn unseal(&mut self, s: u32) {
        if !self.unsealed[s as usize] {
            self.unsealed[s as usize] = true;
            self.grew += 1;
            if self.leak[s as usize] {
                self.escape(&AV::site(s)); // (its keys may now be accessors the read-only function runs)
            }
            if self.copied_to.contains_key(&s) {
                self.copy_lost(s); // (predict_copy.rs)
            }
        }
    }
    /// Static method `keys[ki]` of class site `s` is the class body's (one definition), even when `s` escaped: nothing the
    /// solve follows assigns or deletes it, nothing writes the class by a computed key or reaches it with a defining built-in
    /// (both flow into its Dyn), and no write of the key to an unknown object (which could be the class). A write the solve does not see (a
    /// computed key, a built-in) stops the program: the definition pins the key (`pins`, rt/tsn2_gwatch.h).
    fn cstatic(&mut self, s: u32, ki: u32) -> bool {
        if !self.opts.cstatic || !self.cls.class.contains_key(&s) {
            return false;
        }
        // (readers: the facts below only grow; the function re-runs when one does)
        let cur = self.cur;
        for k in [NK::Inh(ki | INH_TW_BIT), NK::Dyn(s)] {
            let n = self.node(k);
            if self.reader_set.insert((n, cur)) {
                self.readers[n as usize].push(cur);
            }
        }
        self.cstatic_now(s, ki)
    }
    /// `cstatic` on the facts as they are (after the solve: whether the definition pins the key)
    fn cstatic_now(&self, s: u32, ki: u32) -> bool {
        let empty = |k: NK| self.nid.get(&k).is_none_or(|&n| self.nodes[n as usize].is_empty());
        let k = &self.keys[ki as usize];
        self.opts.cstatic
            && self.cls.class.contains_key(&s)
            && self.cls.static_defs.get(&(s, k.clone())).copied() == Some(1)
            && class::is_static_member(self, s, k)
            && empty(NK::Inh(ki | INH_TW_BIT))
            && empty(NK::Dyn(s))
    }
    /// The facts a read-only parameter's summary (predict_ro.rs) relies on beyond its literal's own keys: no accessor
    /// Object.prototype may have when it reads computed keys, the built-ins it calls intact (readers: they only grow, and
    /// a function they reach makes the flow run again)
    fn ro_facts(&mut self, keys: &[String]) -> bool {
        keys.iter().all(|k| match k.as_str() {
            ro::ANY | ro::ANY_T => self.read(NK::Inh(INH_ALL)).is_empty() && self.read(NK::Inh(INH_ACC)).is_empty(),
            ro::NAT_ISARRAY => !pspec::all_off() && self.gobj_key_fixed("Array", "isArray"),
            ro::NAT_HASOWN => !pspec::all_off() && self.gobj_key_fixed("Object", "hasOwn"),
            _ => true,
        })
    }
    /// site `s` is read by code that keeps only what it reads: everything its nodes hold (now and later) escapes
    fn leak_contents(&mut self, s: u32) {
        if self.leak[s as usize] || self.esc[s as usize] {
            return;
        }
        self.leak[s as usize] = true;
        self.grew += 1;
        for si in 0..self.site_nodes[s as usize].len() {
            let n = self.site_nodes[s as usize][si];
            let v = self.nodes[n as usize].clone();
            self.escape(&v);
        }
    }
    /// [[Get]] of a key no own property or modeled prototype has, at Object.prototype: `undefined`, unless the key is one of
    /// Object.prototype's own (Top: a method, `__proto__`) or the program may have written it there (`NK::Inh`). The bool:
    /// the program may have defined keys there as accessors (`INH_ALL`): a read may call a getter with the receiver, a write
    /// a setter (the receiver escapes).
    fn inherited_obj(&mut self, k: &str) -> (AV, bool) {
        let ki = self.key(k);
        let all = !self.read(NK::Inh(INH_ALL)).is_empty() || !self.read(NK::Inh(ki | INH_ACC_BIT)).is_empty();
        if all || OBJ_PROTO_KEYS.contains(&k) || !self.read(NK::Inh(ki)).is_empty() || (num_text(k) && !self.read(NK::Inh(INH_NUM)).is_empty()) {
            (AV::top(), all)
        } else {
            (AV::prim(P_UNDEF), false)
        }
    }
    /// `o.k(args)` reaching Object.prototype's own built-in k (the key is not o's own, the program never put a property of
    /// that name on a built-in prototype): what the built-in gives. It hands the receiver to nobody (toString reads its
    /// @@toStringTag — an accessor there would have taken a defining built-in, the receiver would have escaped); an object
    /// argument is converted to a key or compared: it escapes.
    fn objproto_native(&mut self, k: &str, this: &AV, args: &[AV]) -> Option<AV> {
        let ki = self.key(k);
        if !self.read(NK::Inh(INH_ALL)).is_empty() || !self.read(NK::Inh(ki | INH_ACC_BIT)).is_empty() || !self.read(NK::Inh(ki)).is_empty() {
            return None;
        }
        let r = match k {
            "toString" => AV::prim(P_STR),
            "valueOf" => this.clone(),
            "isPrototypeOf" => AV::prim(P_BOOL),
            "hasOwnProperty" | "propertyIsEnumerable" => {
                for a in args {
                    self.escape(a); // (ToPropertyKey of an object runs its conversion methods)
                }
                AV::prim(P_BOOL)
            }
            _ => return None,
        };
        Some(r)
    }
    /// `TSN_V2_INH_DEBUG=1`: which instruction first wrote a built-in prototype fact (NK::Inh)
    fn inh_debug(&self, ki: u32) {
        let f = &self.funcs[self.cur as usize];
        let what = match ki {
            INH_ALL => "any key".to_string(),
            INH_LEAK => "definer leaked".to_string(),
            INH_ACC => "a known key defined".to_string(),
            INH_NUM => "number keys".to_string(),
            INH_GLOBAL => "a global name".to_string(),
            INH_REFLECT => "Reflect as a value".to_string(),
            INH_PROTO => "a built-in prototype as a value".to_string(),
            INH_OBJVAL => "Object as a value".to_string(),
            INH_GVAL => "a built-in global object as a value".to_string(),
            INH_GALL => "any own key of a built-in global object".to_string(),
            INH_DEF_TA => "defineProperty/setPrototypeOf on unknown/TA".to_string(),
            INH_TW_OBJ => "computed non-prim write on unknown".to_string(),
            INH_TA_PROTO => "typed array prototype exposed".to_string(),
            k if k & INH_GOBJ_BIT != 0 && k & (INH_G_BIT | INH_ACC_BIT) == 0 => format!("any own key of {}", self.keys[(k & !INH_GOBJ_BIT) as usize]),
            k if k & INH_G_BIT != 0 && k & INH_ACC_BIT == 0 => format!("own key {} of a built-in global object", self.keys[(k & !INH_G_BIT) as usize]),
            k if k & INH_ACC_BIT != 0 => format!("key {} defined", self.keys[(k & !INH_ACC_BIT) as usize]),
            k if k & INH_TW_BIT != 0 => format!("key {} written somewhere unknown", self.keys[(k & !INH_TW_BIT) as usize]),
            k if k & INH_DEF_BIT != 0 => format!("key {} defined on unknown/TA", self.keys[(k & !INH_DEF_BIT) as usize]),
            k => format!("key {}", self.keys[k as usize]),
        };
        let op = f.blocks.iter().flat_map(|b| b.insts.iter()).find(|i| i.dst == self.cur_dst).map(|i| format!("{:?}", i.op)).unwrap_or_default();
        eprintln!("inh: {what} by {} ({}) v{}: {op}", f.name, f.locs.first().map(|l| l.url.as_str()).unwrap_or(""), self.cur_dst);
    }
    /// A write of key `k` (None: a computed key) to an unknown receiver (it may be Object.prototype).
    fn write_unknown(&mut self, k: Option<&str>) {
        if let Some(k) = k {
            let ki = self.key(k);
            self.flow(NK::Inh(ki | INH_TW_BIT), &AV::top());
        }
        // (opt seal: only the keys of the exception table are not assumed: predict_seal.rs)
        if self.opts.seal {
            match k {
                Some(k) => self.seal_write(k, false),
                None => self.seal_any(false),
            }
            return;
        }
        if self.proto_free() {
            self.gval_write(k);
            return;
        }
        let n = match k {
            Some(k) => self.key(k),
            None => INH_ALL,
        };
        if k.is_some_and(num_text) {
            self.flow(NK::Inh(INH_NUM), &AV::top()); // (read by the number keys' readers)
        }
        self.flow(NK::Inh(n), &AV::top());
        if n != INH_ALL {
            self.flow(NK::Inh(n | INH_G_BIT), &AV::top()); // (the receiver may be a built-in global object too)
        }
    }
    /// A call of code the analysis does not see, with this receiver and arguments, the method name when it is `o.k(...)`
    /// (DEFINERS: may define any key on Object.prototype when it reaches an unknown value; any unknown call may be such a
    /// built-in once one was read as a value).
    fn unknown_call(&mut self, this: &AV, args: &[AV], k: Option<&str>) {
        self.integ_unknown_call(this, args, k);
        if k.is_some_and(|k| DEFINERS.contains(&k) || k == "deleteProperty") {
            // (`cstatic`: a defining built-in reached that class — any of its keys may have changed, as by a computed key)
            let cs: Vec<u32> = std::iter::once(this).chain(args.iter()).flat_map(|a| a.objs.iter().copied()).filter(|s| self.cls.class.contains_key(s)).collect();
            for s in cs {
                self.flow(NK::Dyn(s), &AV::top());
            }
        }
        // Track property definitions / prototype mutations that could hit an escaped TypedArray or DataView instance.
        if let Some(m) = k
            && matches!(m, "defineProperty" | "__defineGetter__" | "__defineSetter__" | "defineProperties" | "setPrototypeOf" | "assign" | "set")
        {
            let target = if m.starts_with("__define") { Some(this) } else { args.first() };
            let call_info = self.def_inst(self.cur, self.cur_dst).and_then(|i| match &i.op {
                Op::CallMethod(r, _, xs, _) => Some((*r, xs.clone())),
                _ => None,
            });
            let hits_ta = target.is_some_and(|t| {
                let is_global_or_proto = call_info.as_ref().is_some_and(|(_, xs)| {
                    xs.first().is_some_and(|&x| {
                        self.global_name(self.cur, x).is_some_and(|n| matches!(n, "globalThis" | "global" | "window" | "self"))
                            || self.def_inst(self.cur, x).is_some_and(|ins| matches!(&ins.op, Op::GetProp(_, pk) if pk == "prototype"))
                    })
                });
                !is_global_or_proto && (t.top || t.objs.iter().any(|s| self.cls.ta_elems.contains_key(s) || self.cls.dv_sites.contains(s)))
            });
            if hits_ta {
                if matches!(m, "defineProperty" | "__defineGetter__" | "__defineSetter__") {
                    let key_val = call_info.as_ref().and_then(|(_, xs)| if m == "defineProperty" { xs.get(1) } else { xs.first() }).copied();
                    let const_ks: Option<Vec<String>> = key_val.and_then(|kv| {
                        self.const_strs(self.cur, kv).or_else(|| self.wk_symbol(self.cur, kv).map(|w| vec![format!("@@{w}")]))
                    });
                    if let Some(cks) = const_ks {
                        for ck in cks {
                            let ki = self.key(&ck);
                            self.flow(NK::Inh(ki | INH_DEF_BIT), &AV::top());
                        }
                    } else {
                        self.flow(NK::Inh(INH_DEF_TA), &AV::top());
                    }
                } else if matches!(m, "defineProperties" | "setPrototypeOf") {
                    self.flow(NK::Inh(INH_DEF_TA), &AV::top());
                } else if m == "assign" && call_info.as_ref().is_some_and(|(r, _)| self.global_name(self.cur, *r) == Some("Object")) {
                    self.flow(NK::Inh(INH_TW_OBJ), &AV::top());
                } else if m == "set" && call_info.as_ref().is_some_and(|(r, _)| self.global_name(self.cur, *r) == Some("Reflect")) {
                    self.flow(NK::Inh(INH_TW_OBJ), &AV::top());
                }
            }
        }
        if !this.top && !args.iter().any(|a| a.top) {
            return; // Object.prototype is only ever an unknown (Top) value
        }
        // (opt seal: a defining built-in reaches a sealed built-in only for the keys of the exception table)
        if self.opts.seal {
            let named = !self.def_known && k.is_some_and(|k| DEFINERS.contains(&k)) && !args.is_empty();
            if named || (!self.def_known && !args.is_empty() && !self.opts.closed) {
                self.seal_any(true);
            }
            return;
        }
        // a defining built-in by name: its target is the receiver (`__defineGetter__`) or the first argument
        // (`Object.defineProperty(t, …)`, `Reflect.set(t, …)`, `Object.assign(t, …)`)
        // (Object / Reflect, whose own methods the others are, are only ever unknown values: a site's `set` is its own)
        let own = k.is_some_and(|k| k.starts_with("__define"));
        let named = !self.def_known && k.is_some_and(|k| DEFINERS.contains(&k)) && (own || this.top) && {
            let target = if own { Some(this) } else { args.first() };
            target.is_some_and(|t| t.top)
        };
        // (TSN_V2_INH_DEBUG=roots: a leaked definer is not followed, so that every other root shows; the output is unsound)
        let leak = !self.read(NK::Inh(INH_LEAK)).is_empty() && inh_debug_val() != Some("roots");
        // (closed world: a call `define_known` modeled, `o.defineProperty(t, k, d)` / `o.set(t, k, v)`, is that call)
        let leak = leak && !(self.def_known && self.opts.closed) && !(self.opts.closed && self.callee_builtin());
        if !args.is_empty() && (named || leak) {
            if self.proto_free() {
                let dk = if named { self.definer_key() } else { None };
                self.gval_write(dk.as_deref());
                return;
            }
            self.flow(NK::Inh(INH_ALL), &AV::top());
        }
    }
    /// everything reachable from `v` reaches code the analysis does not see
    fn escape(&mut self, v: &AV) {
        if self.dry.is_some() {
            return;
        }
        self.escape_stack.extend(v.objs.iter().copied());
        while let Some(s) = self.escape_stack.pop() {
            if self.esc[s as usize] {
                continue;
            }
            self.esc[s as usize] = true;
            if self.copied_to.contains_key(&s) {
                self.copy_lost(s); // (predict_copy.rs)
            }
            roots::note_escape(s, self.cur, self.cur_dst);
            roots::esc_debug(self, s); // (TSN_V2_ESCDBG)
            self.unsealed[s as usize] = true;
            self.grew += 1;
            for si in 0..self.site_nodes[s as usize].len() {
                let n = self.site_nodes[s as usize][si];
                for ri in 0..self.readers[n as usize].len() {
                    let r = self.readers[n as usize][ri];
                    self.enqueue(r);
                }
                self.escape_stack.extend(self.nodes[n as usize].objs.iter().copied());
            }
            if let Some(&c) = self.cls.finst.get(&s) {
                // an instance of a constructor function: its [[Prototype]] is what `F.prototype` holds (predict_class.rs
                // `protos`), not a node of its own — what that holds escapes with it (unknown code calls the methods), and
                // so does whatever is stored there later (`flow`)
                let kp = self.key("prototype");
                if let Some(&n) = self.nid.get(&NK::Field(c, kp)) {
                    let c = self.nodes[n as usize].objs.clone();
                    self.escape_stack.extend(c);
                }
            }
            if let SiteKind::Closure(f) = self.sites[s as usize] {
                if !self.fn_esc[f as usize] {
                    self.fn_esc[f as usize] = true;
                    let extra = self.args_local[f as usize].as_ref().map_or(0, |(_, a)| 1 + *a);
                    for i in 0..self.funcs[f as usize].nparams + extra {
                        self.flow(NK::Param(f, i), &AV::top());
                    }
                    self.flow(NK::This(f), &AV::top());
                    let n = self.node(NK::Ret(f));
                    let c = self.nodes[n as usize].objs.clone();
                    self.escape_stack.extend(c);
                }
            }
        }
    }

    // ---- operations ----

    fn push_site(&mut self, k: SiteKind) -> u32 {
        self.sites.push(k);
        self.esc.push(false);
        self.unsealed.push(false);
        self.leak.push(false);
        self.site_nodes.push(Vec::new());
        self.lit_arr.push(false);
        self.grew += 1;
        self.sites.len() as u32 - 1
    }
    fn call_fn(&mut self, f: u32, args: &[AV], this: &AV) -> AV {
        if let Some(cw) = self.cond_wraps[f as usize].clone()
            && self.cur_dst != ValId::MAX
            && self.dry.is_none()
        {
            self.enter_fn(f, &[AV::top()], &AV::prim(P_UNDEF));
            let arg = args.first().cloned().unwrap_or(AV::prim(P_UNDEF));
            if arg.is_empty() {
                return AV::default();
            }
            let key = (self.cur, self.cur_dst);
            let s_wrap = match self.cond_wrap_sites.get(&key).copied() {
                Some(s) => s,
                None => {
                    let wk = cw.wrap_key.clone();
                    let s = self.push_site(SiteKind::Obj(Some(Shape { cap: 1, keys: vec![wk.clone()] }), vec![wk]));
                    self.cond_wrap_sites.insert(key, s);
                    s
                }
            };
            let arg_may_truthy = arg.top || !arg.objs.is_empty() || (arg.prim & !(P_UNDEF | P_NULL)) != 0;
            let arg_may_falsy = arg.top || arg.prim != 0;
            let mut truthy_arg = arg.clone();
            truthy_arg.prim &= !(P_UNDEF | P_NULL);
            let chk = if arg_may_truthy { self.get(&truthy_arg, &cw.check_key) } else { AV::default() };
            let chk_may_truthy = arg_may_truthy && (chk.top || !chk.objs.is_empty() || (chk.prim & !(P_UNDEF | P_NULL)) != 0);
            let chk_may_falsy = arg_may_truthy && (chk.top || chk.prim != 0);
            let mut out = AV::default();
            if chk_may_truthy {
                out.join(&truthy_arg);
            }
            if arg_may_falsy || chk_may_falsy {
                let ki = self.key(&cw.wrap_key);
                self.flow(NK::Field(s_wrap, ki), &arg);
                out.join(&AV::site(s_wrap));
            }
            return out;
        }
        self.enter_fn(f, args, this);
        let r = self.read(NK::Ret(f));
        match self.rets[f as usize] {
            // (a function that returns its parameter j: the argument; nothing until it returns at all)
            Some(j) if !r.is_empty() => {
                let mut x = args.get(j as usize).cloned().unwrap_or(AV::prim(P_UNDEF));
                x.join(&self.ret_k[f as usize]);
                x
            }
            _ => r,
        }
    }
    fn enter_fn(&mut self, f: u32, args: &[AV], this: &AV) {
        let (np, rest) = (self.funcs[f as usize].nparams, self.funcs[f as usize].rest);
        let nfixed = if rest { np - 1 } else { np };
        for i in 0..nfixed {
            let a = args.get(i as usize).cloned().unwrap_or(AV::prim(P_UNDEF));
            self.flow(NK::Param(f, i), &a);
        }
        if rest {
            if let Some((_, arity)) = self.args_local[f as usize].as_ref().map(|(_, a)| ((), *a)) {
                let mut joined = AV::prim(P_UNDEF);
                for a in args.iter().skip(nfixed as usize) {
                    joined.join(a);
                }
                self.flow(NK::Param(f, np), &joined);
                for k in 0..arity {
                    let a = args.get(nfixed as usize + k as usize).cloned().unwrap_or(AV::prim(P_UNDEF));
                    self.flow(NK::Param(f, np + 1 + k), &a);
                }
                self.flow(NK::Param(f, nfixed), &AV::top());
            } else {
                // the rest array is not modeled: what it holds escapes, the parameter is unknown
                for a in args.iter().skip(nfixed as usize) {
                    self.escape(a);
                }
                self.flow(NK::Param(f, nfixed), &AV::top());
            }
        }
        self.flow(NK::This(f), this);
    }
    /// [[Call]] of an abstract function value
    fn call_value(&mut self, fv: &AV, args: &[AV], this: &AV) -> AV {
        let mut r = AV::default();
        if fv.top {
            for a in args {
                self.escape(a);
            }
            self.escape(this);
            self.escape(fv); // closures joined into Top: called by code we do not follow
            self.unknown_call(this, args, None);
            return AV::top();
        }
        for &s in &fv.objs {
            if let SiteKind::Closure(f) = self.sites[s as usize] {
                let (cf, cd) = (self.cur, self.cur_dst);
                let x = match self.lib_call(cf, cd, f, args, this) {
                    Some(x) => x,
                    None => self.call_fn(f, args, this),
                };
                r.join(&x);
            } else if matches!(self.sites[s as usize], SiteKind::Bound) {
                let x = self.call_bound(s, args);
                r.join(&x);
            }
        }
        r
    }
    /// [[Call]] of a bound function site: its target with the bound `this` and the bound arguments before `args`
    fn call_bound(&mut self, s: u32, args: &[AV]) -> AV {
        let target = self.read(NK::Meta(s, BOUND_FN));
        let this = self.read(NK::Meta(s, BOUND_THIS));
        let mut av = Vec::new();
        for i in 0.. {
            let ki = self.key(&format!("#{i}"));
            if !self.nid.contains_key(&NK::Field(s, ki)) {
                break;
            }
            let a = self.read(NK::Field(s, ki));
            av.push(a);
        }
        av.extend(args.iter().cloned());
        // (a bound function of a bound function: one level; deeper — or a site bound to itself in a loop — is unknown)
        if target.objs.iter().any(|&t| matches!(self.sites[t as usize], SiteKind::Bound)) {
            for a in &av {
                self.escape(a);
            }
            self.escape(&this);
            self.escape(&target);
            return AV::top();
        }
        self.call_value(&target, &av, &this)
    }
    /// Abstract element(s) of a BF-A rest argument array (either the current function's `args_local` rest parameter, or an
    /// inlined `NewArr` site).
    fn arg_arr_elem(&mut self, fi: u32, arr_v: ValId, idx: Option<u32>) -> Option<AV> {
        if let Some((true, arity)) = self.args_local[fi as usize].as_ref().map(|(set, a)| (set.contains(&arr_v), *a)) {
            let np = self.funcs[fi as usize].nparams;
            return Some(match idx.filter(|&k| k < arity) {
                Some(k) => self.read(NK::Param(fi, np + 1 + k)),
                None => self.read(NK::Param(fi, np)),
            });
        }
        let a = self.refined(fi, arr_v);
        if !a.top && a.prim == 0 && a.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr)) {
            let mut e = AV::prim(P_UNDEF);
            for &s in &a.objs {
                let y = self.read(NK::Elem(s));
                e.join(&y);
            }
            return Some(e);
        }
        None
    }
    fn mark_tup_dirty(&mut self, s: u32) {
        if self.dry.is_some() || !self.tup_len.contains_key(&s) || !self.tup_dirty.insert(s) {
            return;
        }
        self.grew += 1;
        if let Some(&n) = self.nid.get(&NK::Elem(s)) {
            for r in self.readers[n as usize].clone() {
                self.enqueue(r);
            }
        }
    }
    /// Per-index element of a clean fixed-length `Op::NewArr` tuple (len <= 4), None if not a clean tuple.
    fn tup_elem(&mut self, s: u32, idx: usize) -> Option<AV> {
        let &len = self.tup_len.get(&s)?;
        let _ = self.read(NK::Elem(s));
        let d = self.read(NK::Dyn(s));
        let proto_ok = self.read(NK::Inh(INH_ALL)).is_empty()
            && self.read(NK::Inh(INH_NUM)).is_empty()
            && self.read(NK::Inh(INH_ACC)).is_empty();
        if self.esc[s as usize] || self.unsealed[s as usize] || self.tup_dirty.contains(&s) || !d.is_empty() || !proto_ok {
            return None;
        }
        if idx < len as usize {
            Some(self.read(NK::Meta(s, TUP0 + idx as u8)))
        } else {
            Some(AV::prim(P_UNDEF))
        }
    }
    fn arr_iter_proto_ok(&mut self) -> bool {
        let ki_it = self.key("@@iterator");
        let ki_sit = self.key("Symbol.iterator");
        let ki_next = self.key("next");
        self.read(NK::Inh(INH_ALL)).is_empty()
            && self.read(NK::Inh(INH_NUM)).is_empty()
            && self.read(NK::Inh(INH_ACC)).is_empty()
            && self.read(NK::Inh(ki_it)).is_empty()
            && self.read(NK::Inh(ki_it | INH_G_BIT)).is_empty()
            && self.read(NK::Inh(ki_it | INH_ACC_BIT)).is_empty()
            && self.read(NK::Inh(ki_sit)).is_empty()
            && self.read(NK::Inh(ki_sit | INH_G_BIT)).is_empty()
            && self.read(NK::Inh(ki_sit | INH_ACC_BIT)).is_empty()
            && self.read(NK::Inh(ki_next)).is_empty()
            && self.read(NK::Inh(ki_next | INH_G_BIT)).is_empty()
            && self.read(NK::Inh(ki_next | INH_ACC_BIT)).is_empty()
    }
    /// Same-block destructuring step index `0..` of `IterNextOrUndef(it_val)` at `dst` when `it_val` is created by
    /// `GetIterator` earlier in the same basic block with no intervening `IterStep`/`IterRest`.
    fn destruct_step(&self, fi: u32, it_val: ValId, dst: ValId) -> Option<usize> {
        let b = self.funcs[fi as usize].blocks.get(self.cur_blk)?;
        let mut saw_init = false;
        let mut step = 0usize;
        for ins in &b.insts {
            if ins.dst == it_val {
                if matches!(ins.op, Op::Prim(Prim::GetIterator, _)) {
                    saw_init = true;
                } else {
                    return None;
                }
            }
            if ins.dst == dst {
                return saw_init.then_some(step);
            }
            if saw_init {
                match &ins.op {
                    Op::Prim(Prim::IterNextOrUndef | Prim::IterSkip, xs) if xs.first() == Some(&it_val) => step += 1,
                    Op::Prim(Prim::IterStep | Prim::IterRest, xs) if xs.first() == Some(&it_val) => return None,
                    _ => {}
                }
            }
        }
        None
    }
    /// [[Get]](o, k) for one site
    fn get_site(&mut self, s: u32, k: &str) -> AV {
        if let Some(r) = class::get_site(self, s, k) {
            return r;
        }
        let ki = self.key(k);
        let mut r = self.read(NK::Field(s, ki));
        if !self.cstatic(s, ki) {
            let d = self.read(NK::Dyn(s));
            r.join(&d);
        }
        match self.sites[s as usize].clone() {
            SiteKind::Obj(_, keys) => {
                if !keys.iter().any(|x| x == k) {
                    let (x, acc) = self.inherited_obj(k);
                    if acc {
                        self.escape(&AV::site(s)); // a getter may receive the object
                    }
                    r.join(&x);
                }
            }
            SiteKind::Arr => {
                if k == "length" {
                    r.join(&AV::num(Range::U32));
                } else if is_index_key(k) {
                    if let Ok(idx) = k.parse::<usize>()
                        && idx < 4
                        && let Some(tv) = self.tup_elem(s, idx)
                    {
                        r.join(&tv);
                    } else {
                        let e = self.read(NK::Elem(s));
                        r.join(&e);
                        r.join(&AV::prim(P_UNDEF));
                    }
                } else {
                    // Array.prototype / Object.prototype members (the lib methods: their closures)
                    let x = self.lib_proto_get(k);
                    r.join(&x);
                }
            }
            SiteKind::Closure(_) if self.fn_key_plain(s, k) => {
                // a key a function (or base class) lacks: Function.prototype's, else Object.prototype's (`inherited_obj`)
                let (x, acc) = self.inherited_obj(k);
                if acc {
                    self.escape(&AV::site(s)); // a getter may receive the function
                }
                r.join(&x);
            }
            SiteKind::Closure(_) | SiteKind::Bound => {
                r.join(&AV::top()); // Function.prototype members, name, length
            }
            SiteKind::Cell => {}
            // (a weak collection's keys: predict_bctor.rs)
            SiteKind::Weak(_) => {
                let x = self.weak_get(s, k);
                r.join(&x);
            }
            SiteKind::ArrIter => {
                self.escape(&AV::site(s));
                r.join(&AV::top());
            }
        }
        r
    }
    /// A named key of function site `s` that is no own key every function has, no member of Function.prototype and no
    /// static accessor; `s` a plain function or a base class (a derived class inherits its parent's statics): what the
    /// key holds is the site's own field (a static field, an assigned property) or, when absent, what Object.prototype
    /// holds — e.g. a class's `static BASE = new C()`
    fn fn_key_plain(&self, s: u32, k: &str) -> bool {
        const FN_KEYS: &[&str] = &["name", "length", "prototype", "caller", "arguments", "call", "apply", "bind", "toString", "constructor"];
        let derived = self.cls.class.get(&s).is_some_and(|&(ct, _)| self.cls.init.get(&ct).is_none_or(|i| i.derived));
        !pspec::all_off()
            && k.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$')
            && !FN_KEYS.contains(&k)
            && !derived
            && !self.cls.accessor_keys.get(&s).is_some_and(|a| a.contains(k))
    }
    fn get(&mut self, o: &AV, k: &str) -> AV {
        if o.top {
            return AV::top();
        }
        let mut r = AV::default();
        if o.prim & P_STR != 0 {
            if k == "length" {
                r.join(&AV::num(Range::U32));
            } else if is_index_key(k) {
                r.join(&AV::prim(P_STR | P_UNDEF));
            } else {
                r.join(&AV::top());
            }
        }
        if o.prim & (P_NUM | P_BOOL | P_BIG) != 0 {
            r.join(&AV::top());
        }
        for &s in &o.objs {
            let x = self.get_site(s, k);
            r.join(&x);
        }
        r
    }
    fn mark_fproto_shared(&mut self, ps: u32) {
        if self.dry.is_none() && self.fproto_shared.insert(ps) {
            self.grew += 1;
            for n in self.site_nodes[ps as usize].clone() {
                for r in self.readers[n as usize].clone() {
                    self.enqueue(r);
                }
            }
        }
    }
    fn note_proto_store(&mut self, o: Option<&AV>, k: Option<&str>, v: &AV) {
        if matches!(k, Some(k) if k != "prototype" && k != "__proto__") {
            return;
        }
        for &vs in &v.objs {
            if let Some(&fc) = self.cls.fproto.get(&vs) {
                let own_ctor = k == Some("prototype") && o.is_some_and(|oa| !oa.top && oa.objs.iter().all(|&os| os == fc));
                if !own_ctor {
                    self.mark_fproto_shared(vs);
                }
            } else if let Some(&fc) = self.cls.finst.get(&vs)
                && let Some(&(_, ps, _)) = self.cls.fctor.get(&fc)
            {
                self.mark_fproto_shared(ps);
            }
        }
    }
    fn set(&mut self, o: &AV, k: &str, v: &AV) {
        self.note_proto_store(Some(o), Some(k), v);
        if o.top {
            self.escape(v);
            self.escape(o); // sites joined into Top: written where we do not follow
            if k == "__proto__" {
                self.flow(NK::Inh(INH_DEF_TA), &AV::top());
            }
            self.write_unknown(Some(k)); // maybe Object.prototype
            return;
        }
        let ki = self.key(k);
        if k == "__proto__" && o.objs.iter().any(|s| self.cls.ta_elems.contains_key(s) || self.cls.dv_sites.contains(s)) {
            self.flow(NK::Inh(INH_DEF_TA), &AV::top());
        }
        if o.objs.iter().any(|s| self.cls.class.contains_key(s)) {
            self.flow(NK::Inh(ki | INH_TW_BIT), &AV::top()); // (an assigned static is no fact: `cstatic`)
        }
        for &s in &o.objs {
            class::set_site(self, s, k, v); // setters of class prototypes (predict_class.rs)
            match self.sites[s as usize].clone() {
                SiteKind::Obj(_, keys) => {
                    if !keys.iter().any(|x| x == k) {
                        self.unseal_store(s, k != "__proto__"); // (predict_ro.rs)
                        if self.inherited_obj(k).1 {
                            // an inherited setter may run with the object and the value
                            self.escape(&AV::site(s));
                            self.escape(v);
                        }
                    }
                    self.flow(NK::Field(s, ki), v);
                }
                SiteKind::Arr if is_index_key(k) => {
                    self.mark_tup_dirty(s);
                    self.flow(NK::Elem(s), v);
                }
                SiteKind::Arr if k == "length" => {
                    self.mark_tup_dirty(s);
                }
                SiteKind::Arr if k == "__proto__" => {
                    // Both indexed reads and methods can now reach arbitrary user code.
                    self.mark_tup_dirty(s);
                    self.escape(&AV::site(s));
                    self.escape(v);
                }
                SiteKind::Arr | SiteKind::Closure(_) | SiteKind::Bound => {
                    if matches!(self.sites[s as usize], SiteKind::Arr) {
                        self.mark_tup_dirty(s);
                    }
                    self.unseal_store(s, k != "__proto__");
                    if self.inherited_obj(k).1 {
                        self.escape(&AV::site(s));
                        self.escape(v);
                    }
                    self.flow(NK::Field(s, ki), v);
                }
                SiteKind::Cell => {}
                SiteKind::Weak(_) | SiteKind::ArrIter => {
                    self.escape(&AV::site(s));
                    self.escape(v);
                }
            }
        }
    }
    /// CreateDataProperty / DefinePropertyOrThrow of a data property (a class's methods and fields): the target's own property,
    /// whatever its prototypes hold (no setter runs, no read-only key of a prototype refuses it).
    fn define_own(&mut self, o: &AV, k: &str, v: &AV) {
        self.note_proto_store(Some(o), Some(k), v);
        let ki = self.key(k);
        for &s in &o.objs {
            match &self.sites[s as usize] {
                SiteKind::Obj(_, keys) => {
                    if !keys.iter().any(|x| x == k) {
                        self.unseal(s);
                    }
                }
                SiteKind::Arr if is_index_key(k) => {
                    self.mark_tup_dirty(s);
                    self.flow(NK::Elem(s), v);
                    continue;
                }
                SiteKind::Arr | SiteKind::Closure(_) | SiteKind::Bound => {
                    if matches!(self.sites[s as usize], SiteKind::Arr) {
                        self.mark_tup_dirty(s);
                    }
                    self.unseal(s);
                }
                SiteKind::Cell => continue,
                SiteKind::Weak(_) | SiteKind::ArrIter => {
                    self.escape(&AV::site(s));
                    self.escape(v);
                    continue;
                }
            }
            self.flow(NK::Field(s, ki), v);
        }
    }
    fn get_elem(&mut self, o: &AV, k: &AV) -> AV {
        if o.top {
            return AV::top();
        }
        let mut r = AV::default();
        if o.prim & (P_NUM | P_BOOL | P_BIG) != 0 {
            r.join(&AV::top());
        }
        if o.prim & P_STR != 0 {
            // a string at a number: a one-unit string, or undefined (out of range, not an index) when no built-in prototype
            // got a number-named property
            if pspec::strelem() && k.only_num() && self.read(NK::Inh(INH_ALL)).is_empty() && self.read(NK::Inh(INH_NUM)).is_empty() {
                r.join(&AV::prim(P_STR | P_UNDEF));
            } else {
                r.join(&AV::top());
            }
        }
        // a number, or undefined / null (`a[lo]` where lo is itself an element read that may be out of range): the property
        // names are number strings, "undefined" and "null" — an own one is a node of the site (joined below), an inherited
        // one exists only after a write of that key to an unknown receiver (NK::Inh, read here: a later one re-runs this)
        let numeric_key = k.only_num()
            || (k.primitive() && k.prim & !(P_NUM | P_UNDEF | P_NULL) == 0 && k.prim & P_NUM != 0 && {
                let mut ok = self.read(NK::Inh(INH_ALL)).is_empty() && self.read(NK::Inh(INH_NUM)).is_empty();
                for (bit, name) in [(P_UNDEF, "undefined"), (P_NULL, "null")] {
                    if k.prim & bit != 0 {
                        let ki = self.key(name);
                        ok &= self.read(NK::Inh(ki)).is_empty();
                    }
                }
                ok
            });
        for &s in &o.objs {
            // (an object at a number key: what number-named keys hold, predict_ro.rs `num_read`)
            if numeric_key
                && let Some(x) = self.num_read(s, 0)
            {
                r.join(&x);
                continue;
            }
            let quiet = self.in_getelem && self.cls.inst.contains(&s) && self.tonly.get(self.cur as usize).and_then(|t| t.get(self.cur_dst as usize)).copied().unwrap_or(false) && self.inst_read_quiet(s);
            match self.sites[s as usize] {
                SiteKind::Arr => {
                    if k.only_num() && k.num.int && k.num.lo == k.num.hi && k.num.lo >= 0.0 && k.num.lo < 4.0
                        && let Some(tv) = self.tup_elem(s, k.num.lo as usize)
                    {
                        r.join(&tv);
                        continue;
                    }
                    let e = self.read(NK::Elem(s));
                    r.join(&e);
                    r.join(&AV::prim(P_UNDEF));
                    // a non-index number key names a property; other keys may name anything
                    for n in self.site_nodes[s as usize].clone() {
                        let x = self.nodes[n as usize].clone();
                        r.join(&x);
                    }
                    let d = self.read(NK::Dyn(s));
                    r.join(&d);
                    if !numeric_key {
                        // (any key: an own field, a prototype method — Top holds escaped sites only, so they escape)
                        self.escape(&AV::site(s));
                        r.join(&AV::top());
                    }
                }
                _ if k.only_num() && self.cls.ta_elems.contains_key(&s) => {
                    let e = self.cls.ta_elems[&s].clone();
                    r.join(&e);
                }
                // an object literal (no own accessor: defining one makes it escape) read at any key: any value it holds or
                // will hold, or an inherited one (Top). The read runs none of its code unless Object.prototype may have an
                // accessor, so it does not escape; what its keys hold does (`leak_contents`: Top holds escaped sites only)
                SiteKind::Obj(..) if !self.cls.inst.contains(&s) && !self.cls.proto_class.contains_key(&s) => {
                    if !self.read(NK::Inh(INH_ALL)).is_empty() || !self.read(NK::Inh(INH_ACC)).is_empty() {
                        self.escape(&AV::site(s));
                    } else if !(self.in_getelem && self.tonly.get(self.cur as usize).and_then(|t| t.get(self.cur_dst as usize)).copied().unwrap_or(false)) {
                        self.leak_contents(s); // (a value only tested goes nowhere: predict_ro.rs `test_only`)
                    }
                    r.join(&AV::top());
                }
                // (a class instance read by a key only tested, running no accessor: predict_ro.rs `inst_read_quiet`)
                _ if quiet => {
                    r.join(&AV::top());
                }
                _ => {
                    self.escape(&AV::site(s));
                    r.join(&AV::top());
                }
            }
        }
        r
    }
    fn set_elem(&mut self, o: &AV, k: &AV, v: &AV) {
        if !k.only_num() {
            self.note_proto_store(Some(o), None, v);
        }
        if o.top {
            self.escape(v);
            self.escape(o);
            if !k.only_num() && (v.top || v.objs.iter().any(|&s| matches!(self.sites[s as usize], SiteKind::Closure(_) | SiteKind::Bound))) {
                self.flow(NK::Inh(INH_TW_OBJ), &AV::top());
            }
            if self.opts.seal {
                let sk = self.sym_key.take();
                self.write_unknown(sk.as_deref().filter(|s| !s.is_empty()));
                return;
            }
            match self.sym_key.take() {
                // (number keys of a built-in global object: no key `intact` reads)
                sk if self.proto_free() => match sk {
                    _ if k.only_num() => self.gval_write(Some("")),
                    Some(s) => self.gval_write(Some(&s)),
                    None => {
                        self.cur_gw_rt = true;
                        self.gval_write(None)
                    }
                },
                _ if k.only_num() => self.flow(NK::Inh(INH_NUM), &AV::top()), // number strings only
                Some(s) if s.is_empty() => self.flow(NK::Inh(INH_NUM), &AV::top()), // (predict_inh.rs `key_class`)
                Some(s) => self.write_unknown(Some(&s)),                         // a well-known symbol
                None => self.write_unknown(None),
            }
            return;
        }
        for &s in &o.objs {
            match self.sites[s as usize] {
                SiteKind::Arr if k.only_num() => {
                    self.mark_tup_dirty(s);
                    self.flow(NK::Elem(s), v);
                    self.flow(NK::Dyn(s), v); // 1.5, -1: named properties
                }
                SiteKind::Cell => {}
                SiteKind::Weak(_) | SiteKind::ArrIter => {
                    self.escape(&AV::site(s));
                    self.escape(v);
                }
                // an element of a typed array: the value is converted (an object's valueOf runs), not kept
                _ if self.cls.ta_elems.contains_key(&s)
                    && !k.top
                    && k.objs.is_empty()
                    && k.prim & !(P_NUM | P_BIG | P_UNDEF | P_NULL | P_BOOL) == 0 =>
                {
                    self.escape(v);
                    for (bit, name) in [(P_UNDEF, "undefined"), (P_NULL, "null"), (P_BOOL, "true")] {
                        if k.prim & bit != 0 {
                            let ki = self.key(name);
                            self.flow(NK::Field(s, ki), v);
                            if bit == P_BOOL {
                                let ki = self.key("false");
                                self.flow(NK::Field(s, ki), v);
                            }
                        }
                    }
                }
                _ => {
                    if self.cls.ta_elems.contains_key(&s) || self.cls.dv_sites.contains(&s) {
                        self.flow(NK::Inh(INH_DEF_TA), &AV::top());
                    }
                    self.unseal_store(s, k.only_num());
                    self.flow(NK::Elem(s), v);
                    self.flow(NK::Dyn(s), v);
                }
            }
        }
    }
    /// `o.k(args)`: own function-valued properties are called; on arrays, the Array.prototype natives the runtime has are
    /// modeled (which callbacks they call with what); anything else is a call of unknown code.
    fn call_method(&mut self, fi: u32, dst: ValId, o: &AV, k: &str, args: &[AV]) -> AV {
        if let Some(r) = self.string_method(fi, dst, o, k, args) {
            return r;
        }
        if let Some(r) = self.number_method(o, k, args) {
            return r; // (predict_natives.rs)
        }
        if o.top || o.prim & (P_STR | P_NUM | P_BOOL | P_BIG) != 0 {
            for a in args {
                self.escape(a);
            }
            self.escape(o);
            self.unknown_call(o, args, Some(k));
            if o.top || o.objs.is_empty() {
                return AV::top();
            }
        }
        let mut r = if o.prim & (P_STR | P_NUM | P_BOOL | P_BIG) != 0 { AV::top() } else { AV::default() };
        for &s in &o.objs.clone() {
            let this = AV::site(s);
            let ki = self.key(k);
            let mut own = self.read(NK::Field(s, ki));
            if !self.cstatic(s, ki) {
                let d = self.read(NK::Dyn(s));
                own.join(&d);
            }
            let x = self.call_value(&own, args, &this);
            r.join(&x);
            let is_obj_lit_key = matches!(&self.sites[s as usize], SiteKind::Obj(_, keys) if keys.iter().any(|x| x == k));
            if self.esc[s as usize] && !self.cstatic(s, ki) {
                // escaped: its methods may be anything
                for a in args {
                    self.escape(a);
                }
                self.unknown_call(&this, args, Some(k));
                r.join(&AV::top());
                continue;
            }
            if self.opts.fctor
                && let SiteKind::Closure(f) = self.sites[s as usize]
                && !self.cls.class.contains_key(&s)
                && matches!(k, "call" | "apply" | "bind")
                && own.is_empty()
                && self.inherited_obj(k) == (AV::prim(P_UNDEF), false)
            {
                // Function.prototype.call / apply / bind of a function of the program (no own property of that name on it,
                // none the program put on a built-in prototype): the function is called with the receiver given
                let fo = AV::site(s);
                let t = args.first().cloned().unwrap_or(AV::prim(P_UNDEF));
                let np = self.funcs[f as usize].nparams as usize;
                match k {
                    "call" => {
                        let x = self.call_value(&fo, args.get(1..).unwrap_or(&[]), &t);
                        r.join(&x);
                    }
                    "apply" => {
                        // the elements of proven arrays (any of them at any position, or undefined past the end); no
                        // array (undefined / null): no arguments; anything else: unknown arguments
                        let a = args.get(1).cloned().unwrap_or(AV::prim(P_UNDEF));
                        let e = if !a.top && a.prim & !(P_UNDEF | P_NULL) == 0 && a.objs.iter().all(|&x| matches!(self.sites[x as usize], SiteKind::Arr)) {
                            let mut e = AV::prim(P_UNDEF);
                            for &x in &a.objs {
                                let y = self.read(NK::Elem(x));
                                e.join(&y);
                            }
                            e
                        } else {
                            AV::top()
                        };
                        let x = self.call_value(&fo, &vec![e; np], &t);
                        r.join(&x);
                    }
                    _ => match self.site_at.get(&(fi, dst)).copied().filter(|&b| matches!(self.sites[b as usize], SiteKind::Bound)) {
                        Some(b) => {
                            // the bound function: a site (SiteKind::Bound) that holds the target, `this` and the arguments
                            self.flow(NK::Meta(b, BOUND_FN), &fo);
                            self.flow(NK::Meta(b, BOUND_THIS), &t);
                            for (i, a) in args.iter().skip(1).enumerate() {
                                let ki = self.key(&format!("#{i}"));
                                self.node(NK::Field(b, ki));
                                self.flow(NK::Field(b, ki), a);
                            }
                            r.join(&AV::site(b));
                        }
                        None => {
                            for a in args {
                                self.escape(a);
                            }
                            self.escape(&fo);
                            r.join(&AV::top());
                        }
                    },
                }
                continue;
            }
            match self.sites[s as usize].clone() {
                // A patched array method can store unrelated elements and return
                // any value. Register dependencies here, before modeling its effects.
                SiteKind::Arr if !self.read(NK::Inh(ki)).is_empty() || !self.read(NK::Inh(INH_ALL)).is_empty() => {
                    r.join(&self.call_value(&AV::top(), args, &this));
                }
                SiteKind::Arr => {
                    let x = self.array_native(fi, dst, s, k, args);
                    r.join(&x);
                }
                SiteKind::Obj(..) if is_obj_lit_key => {}
                SiteKind::Weak(map) => match self.weak_method(s, map, k, args) {
                    Some(x) => {
                        r.join(&x);
                    }
                    None => {
                        for a in args {
                            self.escape(a);
                        }
                        self.escape(&this);
                        self.unknown_call(&this, args, Some(k));
                        r.join(&AV::top());
                    }
                },
                _ => {
                    // (a method of the program or Object.prototype's built-in: predict_class.rs `inherited_call`)
                    if OBJ_PROTO_KEYS.contains(&k)
                        && let Some(m) = class::inherited_call(self, s, k)
                        && let Some(b) = self.objproto_native(k, &this, args)
                    {
                        let x = self.call_value(&m, args, &this);
                        r.join(&x);
                        r.join(&b);
                        continue;
                    }
                    if let Some(m) = class::inherited(self, s, k) {
                        // a class member through the prototype chain (predict_class.rs)
                        let x = self.call_value(&m, args, &this);
                        r.join(&x);
                        continue;
                    }
                    // (a function object: the same below Function.prototype's own keys — `F.make = ...; F.make()`)
                    let plain_fn = matches!(self.sites[s as usize], SiteKind::Closure(_)) && !self.cls.class.contains_key(&s) && !FN_PROTO_KEYS.contains(&k);
                    if self.opts.fctor && (plain_fn || matches!(self.sites[s as usize], SiteKind::Obj(..))) {
                        // a plain object without the key as a literal's: its own value (called above: `exports.f = ...`
                        // on a module's exports object, a key added later) or Object.prototype's, as `get_site` reads it
                        // — undefined there is a TypeError, nothing is called
                        if let Some(x) = self.objproto_native(k, &this, args) {
                            r.join(&x);
                            continue;
                        }
                        let (m, acc) = self.inherited_obj(k);
                        if acc {
                            self.escape(&this);
                        }
                        let x = self.call_value(&m, args, &this);
                        r.join(&x);
                        continue;
                    }
                    // inherited member: unknown code (or a TypeError)
                    for a in args {
                        self.escape(a);
                    }
                    self.escape(&this);
                    self.unknown_call(&this, args, Some(k));
                    r.join(&AV::top());
                }
            }
        }
        r
    }
    /// `s.k(args)` on a receiver that is only strings, String.prototype intact for `k` (no write of the key to an unknown
    /// receiver, no defining built-in reached an unknown value: the `NK::Inh` facts), primitive arguments (no valueOf /
    /// toString / Symbol.replace runs): the built-in's result kind. None: not modeled (the generic path).
    fn string_method(&mut self, fi: u32, dst: ValId, o: &AV, k: &str, args: &[AV]) -> Option<AV> {
        // (undefined / null receivers throw: they add nothing)
        if o.top || !o.objs.is_empty() || o.prim & !(P_UNDEF | P_NULL) != P_STR || !args.iter().all(|a| a.primitive()) {
            return None;
        }
        let r = match k {
            "charCodeAt" | "codePointAt" => {
                let mut r = AV::num(Range::ANY); // a code unit, or NaN out of range
                if k == "codePointAt" {
                    r.join(&AV::prim(P_UNDEF));
                }
                r
            }
            "indexOf" | "lastIndexOf" | "search" => AV::num(Range::new(-1.0, U32_MAX - 1.0)),
            "localeCompare" => AV::num(Range::ANY),
            "includes" | "startsWith" | "endsWith" => AV::prim(P_BOOL),
            "slice" | "substring" | "substr" | "toUpperCase" | "toLowerCase" | "trim" | "trimStart" | "trimEnd" | "padStart" | "padEnd" | "repeat" | "charAt" | "concat" | "toString" | "valueOf" | "replaceAll" | "replace" | "normalize" => AV::prim(P_STR),
            "at" => AV::prim(P_STR | P_UNDEF),
            "split" => {
                let d = *self.site_at.get(&(fi, dst))?;
                self.flow(NK::Elem(d), &AV::prim(P_STR));
                AV::site(d)
            }
            _ => return None,
        };
        // String.prototype intact for k (or pinned: pins.rs)
        if !self.str_fixed(k) {
            return None;
        }
        Some(r)
    }
    fn array_native(&mut self, fi: u32, dst: ValId, s: u32, k: &str, args: &[AV]) -> AV {
        if !matches!(k, "slice" | "concat" | "indexOf" | "lastIndexOf" | "includes" | "join" | "at" | "map" | "filter" | "forEach" | "every" | "some" | "find" | "findIndex" | "reduce" | "reduceRight" | "flat" | "flatMap" | "keys" | "values" | "entries") {
            self.mark_tup_dirty(s);
        }
        if self.lib.by_key.contains_key(k) {
            return self.array_model(fi, dst, s, k, args);
        }
        let this = AV::site(s);
        let arg = |i: usize| args.get(i).cloned().unwrap_or(AV::prim(P_UNDEF));
        let elem = |g: &mut G| g.read(NK::Elem(s));
        match k {
            "push" => {
                for a in args {
                    self.flow(NK::Elem(s), a);
                }
                AV::num(Range::U32)
            }
            "pop" => {
                let mut e = elem(self);
                e.join(&AV::prim(P_UNDEF));
                e
            }
            "join" => {
                // ToString of the elements (objects: their toString may run user code)
                let e = elem(self);
                let a0 = arg(0);
                if !e.primitive() {
                    self.escape(&e);
                }
                if !a0.primitive() {
                    self.escape(&a0);
                }
                AV::prim(P_STR)
            }
            // (the position argument a primitive: no valueOf runs; elements are compared or moved, no user code runs and the
            // array stays where it is, as push / pop)
            "indexOf" | "lastIndexOf" if arg(1).primitive() => AV::num(Range::new(-1.0, U32_MAX - 1.0)),
            "unshift" => {
                for a in args {
                    self.flow(NK::Elem(s), a);
                }
                self.ek_gen.insert(s);
                AV::num(Range::U32)
            }
            "shift" | "at" if arg(0).primitive() => {
                if k == "shift" {
                    self.ek_gen.insert(s);
                }
                let mut e = elem(self);
                e.join(&AV::prim(P_UNDEF));
                e
            }
            "includes" if arg(1).primitive() => AV::prim(P_BOOL),
            // (in place, the array itself back: fill stores its value at every index between primitive bounds (no valueOf
            // runs), reverse moves the elements; a frozen array throws, nothing else runs)
            "fill" if arg(1).primitive() && arg(2).primitive() => {
                self.flow(NK::Elem(s), &arg(0));
                self.ek_gen.insert(s);
                this
            }
            "reverse" => {
                self.ek_gen.insert(s);
                this
            }
            // copies into a new array (the call's site): no user code runs when the array has no own `constructor`
            // (species), slice's bounds are primitives (no valueOf) and concat's arguments are arrays or primitives (no
            // isConcatSpreadable object)
            "slice" | "concat" if {
                let ck = self.key("constructor");
                // (no computed-key property: Symbol.isConcatSpreadable)
                let plain = |g: &G, x: u32| {
                    matches!(g.sites[x as usize], SiteKind::Arr)
                        && !g.esc[x as usize]
                        && g.nid.get(&NK::Field(x, ck)).is_none_or(|&n| g.nodes[n as usize].is_empty())
                        && g.nid.get(&NK::Dyn(x)).is_none_or(|&n| g.nodes[n as usize].is_empty())
                };
                plain(self, s)
                    && self.site_at.contains_key(&(fi, dst))
                    && if k == "slice" { args.iter().all(|a| a.primitive()) } else { args.iter().all(|a| !a.top && a.objs.iter().all(|&x| plain(self, x))) }
            } =>
            {
                let d = self.site_at[&(fi, dst)];
                let e = elem(self);
                self.flow(NK::Elem(d), &e);
                if k == "concat" {
                    for a in args {
                        let mut x = AV { prim: a.prim, num: a.num, ..AV::default() };
                        for &o in &a.objs {
                            let el = self.read(NK::Elem(o));
                            x.join(&el);
                        }
                        self.flow(NK::Elem(d), &x);
                    }
                }
                AV::site(d)
            }
            _ => {
                for a in args {
                    self.escape(a);
                }
                self.escape(&this);
                AV::top()
            }
        }
    }

    /// the abstract result of one instruction
    /// A cell (`NewCell`, instruction `i` of the current block) that is stored into before any other use on every path:
    /// its initial value is never read, so it does not flow into the cell's node (`const xs = []` captured by a closure
    /// made after it: loads through the cell see only the array, not the cell's initial undefined). Nothing reaches the
    /// cell without naming it; an exception edge to a handler of this function before the store fails the test (the
    /// handler could read it), one out of the function does not (the cell is not reachable from anywhere else yet).
    /// Forward must-analysis from the NewCell over the blocks it dominates (pure function of the MIR).
    fn cell_init_overwritten(&self, fi: u32, i: &mir::Inst) -> bool {
        let f = &self.funcs[fi as usize];
        let c = i.dst;
        let Some(b0) = f.blocks.get(self.cur_blk) else { return false };
        let Some(pos) = b0.insts.iter().position(|j| j.dst == c) else { return false };
        if f.blocks.iter().map(|b| b.insts.len()).sum::<usize>() > 4000 {
            return false;
        }
        let names = |t: &Term| -> bool {
            match t {
                Term::Jump(_, a) => a.contains(&c),
                Term::Branch(x, _, ta, _, fa) => *x == c || ta.contains(&c) || fa.contains(&c),
                Term::Return(x) | Term::Throw(x, _, _) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } => *x == c || matches!(t, Term::Throw(_, mir::Exc::To(_, a), _) if a.contains(&c)),
                Term::Unreachable => false,
            }
        };
        // state at block entry: Some(initialized on every path so far)
        let mut st: Vec<Option<bool>> = vec![None; f.blocks.len()];
        let mut work = vec![(self.cur_blk, pos + 1, false)];
        // In the NewCell's own block, before the store: closures that capture the cell (`held`, e.g. hoisted function
        // declarations made before `let x = ...` runs) and the cells made after it that hold only them. Nothing can call
        // a held closure before it is used in any other way, so it cannot read the cell yet (cell_hold).
        let (mut held, mut fresh) = (Vec::new(), Vec::new());
        while let Some((bi, from, mut init)) = work.pop() {
            let b = &f.blocks[bi];
            let start = bi == self.cur_blk && from == pos + 1;
            for (k, j) in b.insts.iter().enumerate().skip(from) {
                if bi == self.cur_blk && k == pos {
                    init = false; // the loop came back to the NewCell: a new cell
                    continue;
                }
                if let Op::StoreCell(cc, x) = &j.op
                    && *cc == c
                {
                    if *x == c {
                        return false;
                    }
                    init = true;
                    continue;
                }
                if !init && start {
                    match cell_hold(&j.op, j.dst, c, &mut held, &mut fresh) {
                        Some(true) => continue,
                        Some(false) => return false,
                        None => {}
                    }
                }
                if !init && (operands(&j.op).iter().any(|x| *x == c || held.contains(x)) || matches!(j.exc, mir::Exc::To(..))) {
                    return false;
                }
            }
            if !init && (names(&b.term) || !held.is_empty()) {
                return false;
            }
            for (t, _) in mir::edges(b) {
                let t = t as usize;
                let new = match st[t] {
                    None => Some(init),
                    Some(old) => Some(old && init),
                };
                if new != st[t] {
                    st[t] = new;
                    work.push((t, 0, new.unwrap()));
                }
            }
        }
        true
    }
    fn transfer(&mut self, fi: u32, i: &mir::Inst) -> AV {
        // Built-in initialization wires the typed-array prototype chain
        // itself. Synthesized instructions often have no source offset.
        fn initializes_views(f: &mir::Func) -> bool {
            f.is_init && f.locs.first().is_some_and(|l| matches!(l.url.as_str(),
                "tsn:/lib/node/internal/bytes.ts" | "tsn:/lib/node/internal/globals.ts"))
        }
        let v = |g: &G, x: ValId| g.refined(fi, x);
        self.cur_dst = i.dst;
        // Legacy method decorators are applied by a helper with ([decorators], target, key, null).
        // The helper may be imported or aliased, and its defineProperty may see only an unknown
        // target and a computed key. Record the possible write before losing the literal key at
        // the call boundary. As in set(), this invalidates both cstatic reads and the pin itself.
        if self.opts.cstatic
            && let Op::CallDirect(_, xs) | Op::Call(_, _, xs) | Op::CallMethod(_, _, xs, _) | Op::CallMethodElem(_, _, xs, _) = &i.op
            && let [ds, target, key, desc] = xs.as_slice()
            && matches!(self.def_inst(fi, *desc).map(|d| &d.op), Some(Op::Const(Const::Null)))
            && matches!(self.def_inst(fi, *ds).map(|d| &d.op), Some(Op::NewArr(_)))
        {
            let a = v(self, *target);
            if let Some(k) = self.const_str(fi, *key) {
                if a.top || a.objs.iter().any(|s| self.cls.class.contains_key(s)) {
                    let ki = self.key(&k);
                    self.flow(NK::Inh(ki | INH_TW_BIT), &AV::top());
                }
            } else {
                for s in a.objs {
                    if self.cls.class.contains_key(&s) {
                        self.flow(NK::Dyn(s), &AV::top());
                    }
                }
            }
        }
        match &i.op {
            Op::Class(..) | Op::Construct(..) if class::handles(i) => class::transfer(self, fi, i),
            // Only the generated C wrapper sees this reference. Its call
            // is seeded in solve_program. Other escapes still widen it.
            Op::Native(n, _) if n == crate::embed::CAPTURE => AV::prim(P_UNDEF),
            Op::Native(n, xs) if n.starts_with("__tsn2_js_") && n != "__tsn2_js_install_array" => {
                let avs: Vec<AV> = xs.iter().map(|&x| v(self, x)).collect();
                match self.lib_native(fi, i.dst, n, &avs) {
                    Some(r) => r,
                    None => {
                        for a in &avs {
                            self.escape(a);
                        }
                        if let Some((t, rest)) = avs.split_first() {
                            self.unknown_call(t, rest, None);
                        }
                        AV::top()
                    }
                }
            }
            Op::Native(n, xs)
                if matches!(
                    n.as_str(),
                    "__tsn2_ta_len" | "__tsn2_ta_off" | "__tsn2_ab_len" | "__tsn2_sab_len" | "__tsn2_anyab_len"
                        | "__tsn2_ta_ek" | "__tsn2_is_ab" | "__tsn2_is_sab" | "__tsn2_is_view" | "__tsn2_ab_detached"
                        | "__tsn2_dv_get" | "__tsn2_dv_set" | "__tsn2_dv_init" | "__tsn2_ta_len_init" | "__tsn2_bytes_init"
                        | "__tsn2_blen_init" | "__tsn2_ta_buffer" | "__tsn2_ab_alloc_unsafe" | "__tsn2_bytes_copy"
                        | "__tsn2_bytes_cmp" | "__tsn2_bytes_index" | "__tsn2_ta_fill" | "__tsn2_ta_set"
                        | "__tsn2_ta_new" | "__tsn2_ta_view" | "__tsn2_ta_alloc_unsafe" | "__tsn2_buf_from_string"
                        | "__tsn2_buf_to_string" | "__tsn2_buf_write" | "__tsn2_byte_length" | "__tsn2_ta_copy_within"
                        | "__tsn2_mark_native" | "__tsn2_fs_read_into" | "__tsn2_fs_write_from" | "__tsn2_fs_read_all"
                ) =>
            {
                let avs: Vec<AV> = xs.iter().map(|&x| v(self, x)).collect();
                let is_ta_ctors = |cls: &class::Tab, nt: &AV| {
                    !nt.top
                        && nt.prim == 0
                        && !nt.objs.is_empty()
                        && nt.objs.iter().all(|c| cls.inst_of.get(c).is_some_and(|s| cls.ta_elems.contains_key(s) || cls.dv_sites.contains(s)))
                };
                let is_ta_vals = |cls: &class::Tab, a: &AV| {
                    !a.top && a.prim == 0 && !a.objs.is_empty() && a.objs.iter().all(|s| cls.ta_elems.contains_key(s))
                };
                match n.as_str() {
                    "__tsn2_ta_len" | "__tsn2_ta_off" | "__tsn2_ab_len" | "__tsn2_sab_len" | "__tsn2_anyab_len" => AV::num(Range::U32),
                    "__tsn2_ta_ek" => AV::num(Range::new(0.0, 11.0)),
                    "__tsn2_is_ab" | "__tsn2_is_sab" | "__tsn2_is_view" | "__tsn2_ab_detached" => AV::prim(P_BOOL),
                    "__tsn2_dv_init" | "__tsn2_ta_len_init" | "__tsn2_bytes_init" | "__tsn2_blen_init" | "__tsn2_mark_native" => AV::prim(P_UNDEF),
                    "__tsn2_fs_read_all" => {
                        if let Some(fd) = avs.first() {
                            self.to_primitive(fd);
                        }
                        AV::top()
                    }
                    "__tsn2_fs_read_into" | "__tsn2_fs_write_from" => {
                        for idx in [0, 2, 3, 4] {
                            if let Some(a) = avs.get(idx) {
                                self.to_primitive(a);
                            }
                        }
                        if let Some(buf) = avs.get(1)
                            && !is_ta_vals(&self.cls, buf)
                            && !(!buf.top && buf.prim == 0 && !buf.objs.is_empty() && buf.objs.iter().all(|s| self.cls.dv_sites.contains(s)))
                        {
                            self.escape(buf);
                        }
                        AV::num(Range::U32)
                    }
                    "__tsn2_ta_buffer" => AV::top(),
                    "__tsn2_ab_alloc_unsafe" => {
                        if let Some(sz) = avs.first() {
                            self.to_primitive(sz);
                        }
                        AV::top()
                    }
                    "__tsn2_bytes_copy" => {
                        for idx in [1, 3, 4] {
                            if let Some(a) = avs.get(idx) {
                                self.to_primitive(a);
                            }
                        }
                        AV::num(Range::U32)
                    }
                    "__tsn2_bytes_cmp" => {
                        for idx in [1, 2, 4, 5] {
                            if let Some(a) = avs.get(idx) {
                                self.to_primitive(a);
                            }
                        }
                        AV::num(Range::new(-1.0, 1.0))
                    }
                    "__tsn2_bytes_index" => {
                        if let Some(a) = avs.get(2) {
                            self.to_primitive(a);
                        }
                        AV::num(Range::I32)
                    }
                    "__tsn2_ta_fill" | "__tsn2_ta_copy_within" => {
                        for a in avs.iter().skip(1) {
                            self.to_primitive(a);
                        }
                        AV::prim(P_UNDEF)
                    }
                    "__tsn2_ta_set" => {
                        if let Some(src) = avs.get(1)
                            && !is_ta_vals(&self.cls, src)
                        {
                            self.escape(src);
                            self.unknown_call(src, &[], None);
                        }
                        if let Some(off) = avs.get(2) {
                            self.to_primitive(off);
                        }
                        AV::prim(P_UNDEF)
                    }
                    "__tsn2_ta_new" => {
                        if let Some(ek) = avs.get(1) {
                            self.to_primitive(ek);
                        }
                        if let Some(src) = avs.get(2)
                            && !src.primitive()
                            && !is_ta_vals(&self.cls, src)
                        {
                            let ki_it = self.key("@@iterator");
                            let prim_arr = !src.top
                                && src.prim == 0
                                && !src.objs.is_empty()
                                && self.arr_iter_proto_ok()
                                && src.objs.iter().all(|&s| {
                                    matches!(self.sites[s as usize], SiteKind::Arr)
                                        && !self.esc[s as usize]
                                        && !self.unsealed[s as usize]
                                        && self.read(NK::Dyn(s)).is_empty()
                                        && self.read(NK::Field(s, ki_it)).is_empty()
                                        && self.read(NK::Elem(s)).primitive()
                                });
                            if !prim_arr {
                                self.escape(src);
                                self.unknown_call(src, &[], None);
                            }
                        }
                        for a in avs.iter().skip(3) {
                            self.to_primitive(a);
                        }
                        match self.cls.ta_made.get(&(fi, i.dst)) {
                            Some(&s) => AV::site(s),
                            None => match avs.first() {
                                Some(nt) if is_ta_ctors(&self.cls, nt) => {
                                    let is_lib = self.funcs[fi as usize].locs.iter().any(|l| l.url.starts_with("tsn:/lib/"));
                                    let mut r = AV::default();
                                    for c in &nt.objs {
                                        let s = if is_lib { self.cls.inst_of[c] } else { self.cls.ta_fresh.get(c).copied().unwrap_or(self.cls.inst_of[c]) };
                                        r.join(&AV::site(s));
                                    }
                                    r
                                }
                                Some(nt) => {
                                    self.escape(nt);
                                    AV::top()
                                }
                                None => AV::top(),
                            },
                        }
                    }
                    "__tsn2_ta_view" | "__tsn2_ta_alloc_unsafe" | "__tsn2_buf_from_string" => {
                        for a in avs.iter().skip(1) {
                            if n != "__tsn2_ta_view" {
                                self.to_primitive(a);
                            }
                        }
                        if n == "__tsn2_ta_view" {
                            for idx in [1, 3, 4] {
                                if let Some(a) = avs.get(idx) {
                                    self.to_primitive(a);
                                }
                            }
                        }
                        match self.cls.ta_made.get(&(fi, i.dst)) {
                            Some(&s) => AV::site(s),
                            None => match avs.first() {
                                Some(nt) if is_ta_ctors(&self.cls, nt) => {
                                    let is_lib = self.funcs[fi as usize].locs.iter().any(|l| l.url.starts_with("tsn:/lib/"));
                                    let mut r = AV::default();
                                    for c in &nt.objs {
                                        let s = if is_lib { self.cls.inst_of[c] } else { self.cls.ta_fresh.get(c).copied().unwrap_or(self.cls.inst_of[c]) };
                                        r.join(&AV::site(s));
                                    }
                                    r
                                }
                                Some(nt) => {
                                    self.escape(nt);
                                    AV::top()
                                }
                                None => AV::top(),
                            },
                        }
                    }
                    "__tsn2_buf_to_string" => {
                        for a in avs.iter().skip(1) {
                            self.to_primitive(a);
                        }
                        AV::prim(P_STR)
                    }
                    "__tsn2_buf_write" => {
                        for a in avs.iter().skip(1) {
                            self.to_primitive(a);
                        }
                        AV::num(Range::U32)
                    }
                    "__tsn2_byte_length" => {
                        for a in &avs {
                            self.to_primitive(a);
                        }
                        AV::num(Range::U32)
                    }
                    "__tsn2_dv_get" => {
                        if let Some(off) = avs.get(1) {
                            self.to_primitive(off);
                        }
                        if let Some(ek) = avs.get(2) {
                            self.to_primitive(ek);
                        }
                        if let Some(ek_av) = avs.get(2)
                            && ek_av.only_num()
                            && ek_av.num.int
                            && ek_av.num.lo == ek_av.num.hi
                            && let Some(r) = ta::dv_elem_av(ek_av.num.lo as i64)
                        {
                            r
                        } else {
                            AV::top()
                        }
                    }
                    "__tsn2_dv_set" => {
                        for a in avs.iter().skip(1).take(3) {
                            self.to_primitive(a);
                        }
                        AV::prim(P_UNDEF)
                    }
                    _ => AV::top(),
                }
            }
            Op::Const(c) => match c {
                Const::Num(n) => AV::num(Range::exact(*n)),
                Const::Str(_) => AV::prim(P_STR),
                Const::Bool(_) => AV::prim(P_BOOL),
                Const::Undef => AV::prim(P_UNDEF),
                Const::Null => AV::prim(P_NULL),
                Const::BigInt(_) => AV::prim(P_BIG),
            },
            Op::Param(n) => match &self.dry {
                Some((df, ps)) if *df == fi => ps[*n as usize].clone(),
                _ => self.read(NK::Param(fi, *n)),
            },
            Op::Unary(op, x) => {
                let a = v(self, *x);
                if a.is_empty() && self.opts.narrow {
                    return AV::default(); // bottom in, bottom out (the operand has no value yet: this has not run)
                }
                // (typeof and ! run no code of their operand: an object stays where it is; the numeric operators convert it)
                if !matches!(op, UnOp::Typeof | UnOp::Not) {
                    self.to_primitive(&a);
                }
                match op {
                    UnOp::Not => AV::prim(P_BOOL),
                    UnOp::Typeof => AV::prim(P_STR),
                    UnOp::BitNot => numeric_result(&a, None, Range::I32, self.opts.big),
                    UnOp::Plus => AV::num(num_of(&a)),
                    UnOp::Neg => {
                        let r = num_of(&a);
                        numeric_result(&a, None, if r.int && (r.lo > 0.0 || r.hi < 0.0) { Range::new(-r.hi, -r.lo) } else { Range::ANY }, self.opts.big)
                    }
                    UnOp::Inc => numeric_result(&a, None, range_bin(BinOp::Add, num_of(&a), Range::exact(1.0)), self.opts.big),
                    UnOp::Dec => numeric_result(&a, None, range_bin(BinOp::Sub, num_of(&a), Range::exact(1.0)), self.opts.big),
                    UnOp::ToNumeric => numeric_result(&a, None, num_of(&a), self.opts.big),
                }
            }
            Op::Bin(op, x, y) => {
                let (a, b) = (v(self, *x), v(self, *y));
                use BinOp::*;
                if (a.is_empty() || b.is_empty()) && self.opts.narrow && !matches!(op, InstanceOf | In) {
                    return AV::default(); // bottom in, bottom out
                }
                if *op == InstanceOf && class::instanceof_plain(self, &b) {
                    return if b.objs.iter().any(|&s| matches!(self.sites[s as usize], SiteKind::Closure(_))) {
                        AV::prim(P_BOOL) // (predict_class.rs)
                    } else {
                        AV::default() // primitive / non-callable plain literal RHS throws TypeError on every path
                    };
                }
                if matches!(op, InstanceOf | In) {
                    // instanceof / in: user code (Symbol.hasInstance, key conversion) and prototype walks are not modeled
                    self.escape(&a);
                    self.escape(&b);
                    return AV::prim(P_BOOL);
                }
                // (`x == null`: no conversion of either side)
                let nullish = |t: &AV| !t.top && t.objs.is_empty() && t.prim != 0 && t.prim & !(P_NULL | P_UNDEF) == 0;
                if !matches!(op, StrictEq | StrictNe) && !(matches!(op, LooseEq | LooseNe) && (nullish(&a) || nullish(&b))) {
                    self.to_primitive(&a);
                    self.to_primitive(&b);
                }
                match op {
                    Lt | Le | Gt | Ge | StrictEq | StrictNe | LooseEq | LooseNe => AV::prim(P_BOOL),
                    Add => {
                        let numeric = |t: &AV| t.primitive() && t.prim & P_STR == 0;
                        // one operand only a string: concatenation (or a throw), whatever the other is
                        let string = |t: &AV| !t.top && t.objs.is_empty() && t.prim == P_STR;
                        if numeric(&a) && numeric(&b) {
                            numeric_result(&a, Some(&b), range_bin(Add, num_of(&a), num_of(&b)), self.opts.big)
                        } else if string(&a) || string(&b) {
                            AV::prim(P_STR)
                        } else {
                            let mut r = AV::prim(P_STR | P_NUM | P_BIG);
                            r.num = Range::ANY;
                            r
                        }
                    }
                    // (two BigInts: a TypeError)
                    UShr => AV::num(range_bin(UShr, num_of(&a), num_of(&b))),
                    _ => numeric_result(&a, Some(&b), range_bin(*op, num_of(&a), num_of(&b)), self.opts.big),
                }
            }
            Op::Truthy(_) | Op::IsNullish(_) => AV::prim(P_BOOL),
            Op::ToNum(x) => {
                let a = v(self, *x);
                self.to_primitive(&a);
                AV::num(num_of(&a))
            }
            Op::TypeChk(x, c) if c.kind == super::types::Kind::Assume => {
                let a = v(self, *x);
                match super::assume::parse(&c.desc) {
                    Some(super::assume::Asm::Prim(_, true)) => AV::num(Range::I32),
                    Some(super::assume::Asm::Prim(tf, false)) => a.meet_kinds(tf),
                    Some(super::assume::Asm::Fn(d)) => match self.fidx.get(&DeclId(d)).copied() {
                        Some(t) => {
                            let objs: Vec<u32> = (0..self.sites.len() as u32).filter(|&s| self.sites[s as usize] == SiteKind::Closure(t)).collect();
                            if objs.is_empty() { a } else { AV { objs, ..AV::default() } }
                        }
                        None => a,
                    },
                    _ => a,
                }
            }
            Op::TypeChk(x, c) if c.kind == super::types::Kind::Hint => v(self, *x),
            Op::TypeChk(x, c) => {
                let mut a = v(self, *x);
                a.ext |= c.tf == 0 && !c.mode.debug() && (a.top || c.kind.distrusted());
                if a.unchecked(c) || !class::field_ok(&self.cls, &self.fidx, c) { a } else { a.meet_kinds(c.tf) }
            }
            Op::ToStr(x) => {
                let a = v(self, *x);
                self.to_primitive(&a);
                AV::prim(P_STR)
            }
            Op::LoadModVar(d) => {
                if let Some(&se) = self.fresh_cjs_loads.get(&(fi, i.dst)) {
                    let _ = self.read(NK::Mod(*d));
                    return AV::site(se);
                }
                let mut r = self.read(NK::Mod(*d));
                if !self.initialized.contains(d) {
                    r.join(&AV::prim(P_UNDEF));
                }
                r
            }
            Op::StoreModVar(d, x) => {
                let a = v(self, *x);
                self.flow(NK::Mod(*d), &a);
                AV::prim(P_UNDEF)
            }
            Op::CallDirect(d, args) => {
                let avs: Vec<AV> = args.iter().map(|&a| v(self, a)).collect();
                match self.fidx.get(d).copied() {
                    Some(f) if self.unused_result(fi, i.dst) => {
                        self.enter_fn(f, &avs, &AV::prim(P_UNDEF));
                        AV::default()
                    }
                    Some(f) => self.call_fn(f, &avs, &AV::prim(P_UNDEF)),
                    None => {
                        for a in &avs {
                            self.escape(a);
                        }
                        AV::top()
                    }
                }
            }
            Op::EvalMods(steps) => {
                for s in steps {
                    self.flow(NK::Mod(s.flag), &AV::top());
                    if let Some(f) = self.fidx.get(&s.func).copied() {
                        self.enter_fn(f, &[], &AV::prim(P_UNDEF));
                    }
                }
                AV::prim(P_UNDEF)
            }
            Op::Builtin(Builtin::ConsoleLog, _) => AV::prim(P_UNDEF), // util.inspect reads, runs no user code
            Op::NewObj(keys, vals) => {
                let s = self.site_at[&(fi, i.dst)];
                for (k, &x) in keys.iter().zip(vals) {
                    let a = v(self, x);
                    self.note_proto_store(None, Some(k), &a);
                    let ki = self.key(k);
                    self.flow(NK::Field(s, ki), &a);
                }
                AV::site(s)
            }
            Op::GetProp(o, k) => {
                if let Some(prev_ks) = self.fresh_cjs_gets.get(&(fi, i.dst)).cloned()
                    && self.read(NK::Inh(INH_ALL)).is_empty()
                    && prev_ks.iter().all(|pk| !self.inherited_obj(pk).1)
                {
                    let (val, acc) = self.inherited_obj(k);
                    if !acc {
                        return val;
                    }
                }
                let a = v(self, *o);
                if self.opts.seal
                    && ((k == "prototype" && a.objs.iter().any(|c| self.cls.ta_ctors.contains(c)))
                        || (matches!(k.as_str(), "__proto__" | "constructor") && a.objs.iter().any(|s| self.cls.ta_elems.contains_key(s)))
                        || (k.ends_with("Array") && matches!(self.global_name(fi, *o), Some("globalThis" | "global" | "window" | "self"))
                            && crate::nodelib::GLOBALS.iter().any(|&(n,m,_)| m == "internal/bytes" && n == k.as_str())))
                    && !initializes_views(&self.funcs[fi as usize])
                {
                    self.flow(NK::Inh(INH_TA_PROTO), &AV::top());
                }
                if a.top
                    && let Some(r) = self.native_get(fi, *o, k)
                {
                    return r;
                }
                if a.top && DEFINERS.contains(&k.as_str()) && (!self.opts.closed || self.may_hold_definer(fi, *o, k)) {
                    if !self.opts.seal {
                        self.flow(NK::Inh(INH_LEAK), &AV::top()); // a defining built-in as a value: any unknown call may be it
                    } else if matches!(k.as_str(), "defineProperty" | "defineProperties" | "setPrototypeOf" | "__defineGetter__" | "__defineSetter__") {
                        self.flow(NK::Inh(INH_DEF_TA), &AV::top());
                    }
                }
                if a.top && k == "Object" && self.opts.closed && !self.opts.seal {
                    self.flow(NK::Inh(INH_OBJVAL), &AV::top()); // `globalThis.Object`
                }
                if a.top && k == "Reflect" && !self.opts.seal {
                    self.flow(NK::Inh(INH_REFLECT), &AV::top()); // `globalThis.Reflect` (predict_inh.rs `may_be_reflect`)
                }
                self.get(&a, k)
            }
            Op::SetProp(o, k, x) => {
                let (a, b) = (v(self, *o), v(self, *x));
                self.set(&a, k, &b);
                AV::prim(P_UNDEF)
            }
            Op::GetElem(o, k) => {
                let (a, b) = (v(self, *o), v(self, *k));
                if b.is_empty() && self.opts.narrow {
                    return AV::default(); // no key yet (bottom): not "any key"
                }
                self.to_primitive(&b);
                if self.opts.seal && (b.top || b.prim & P_STR != 0 || !b.objs.is_empty())
                    && a.objs.iter().any(|s| self.cls.ta_ctors.contains(s) || self.cls.ta_elems.contains_key(s))
                    && !initializes_views(&self.funcs[fi as usize])
                {
                    self.flow(NK::Inh(INH_TA_PROTO), &AV::top());
                }
                // (ckeys: a computed key that yields a defining built-in stops the program, rt/tsn2_closed.h)
                if a.top && (b.top || b.prim & P_STR != 0) && !self.cw_key(fi, *k) && self.may_name_definer(fi, *k) && !self.read_inert(fi, i.dst) {
                    if !self.opts.seal {
                        self.flow(NK::Inh(INH_LEAK), &AV::top()); // `Object[k]`: maybe a defining built-in
                    } else {
                        self.flow(NK::Inh(INH_DEF_TA), &AV::top());
                    }
                }
                self.in_getelem = true;
                let r = self.get_elem(&a, &b);
                self.in_getelem = false;
                r
            }
            Op::SetElem(o, k, x) => {
                let (a, b, c) = (v(self, *o), v(self, *k), v(self, *x));
                if b.is_empty() && self.opts.narrow {
                    return AV::default(); // no key yet (bottom): nothing is stored, no site is unsealed
                }
                self.to_primitive(&b);
                self.sym_key = if a.top { self.key_class(fi, *k) } else { None };
                self.set_elem(&a, &b, &c);
                self.sym_key = None;
                AV::prim(P_UNDEF)
            }
            Op::NewCell(x) => {
                let s = self.site_at[&(fi, i.dst)];
                if !self.cell_init_overwritten(fi, i) {
                    let a = v(self, *x);
                    self.flow(NK::Cell(s), &a);
                }
                AV::site(s)
            }
            Op::LoadCell(c) => {
                let a = v(self, *c);
                if a.top {
                    // a cell set past the k-limit (e.g. an environment shared by many inlined copies of a closure's maker):
                    // any value (Top holds only escaped sites; `a.objs` is empty)
                    return AV::top();
                }
                let mut r = AV::default();
                for &s in &a.objs {
                    let x = self.read(NK::Cell(s));
                    r.join(&x);
                }
                r
            }
            Op::StoreCell(c, x) => {
                let (a, b) = (v(self, *c), v(self, *x));
                if a.top {
                    self.escape(&b); // stored into cells we no longer track
                }
                for &s in &a.objs {
                    self.flow(NK::Cell(s), &b);
                }
                AV::prim(P_UNDEF)
            }
            Op::EnvCell(n) => self.read(NK::Env(fi, *n)),
            Op::EnvVal(n) => self.read(NK::Env(fi, *n)),   // (the slot's node holds the values: mir_capval.rs)
            Op::MakeClosure(d, cells) => {
                let s = self.site_at[&(fi, i.dst)];
                if let Some(&f) = self.fidx.get(d) {
                    for (n, &c) in cells.iter().enumerate() {
                        let a = v(self, c);
                        self.flow(NK::Env(f, n as u32), &a);
                    }
                }
                class::fctor_seed(self, s);
                AV::site(s)
            }
            Op::FuncObj(d) => match self.fidx.get(d).and_then(|f| self.fobj_site.get(f)).copied() {
                Some(s) => {
                    class::fctor_seed(self, s);
                    AV::site(s)
                }
                None => AV::top(),
            },
            Op::Call(f, t, args) => {
                let fv = v(self, *f);
                let tv = v(self, *t);
                let avs: Vec<AV> = args.iter().map(|&a| v(self, a)).collect();
                if fv.top
                    && let Some(r) = self.native_fn_call(fi, *f, &avs)
                {
                    return r; // a built-in conversion (predict_natives.rs)
                }
                if fv.top
                    && let Some(r) = self.bctor_call(fi, i.dst, *f, &avs)
                {
                    return r; // `Array(n)` (predict_bctor.rs)
                }
                self.call_value(&fv, &avs, &tv)
            }
            Op::Construct(f, args, nt, _) => {
                // [[Construct]] is not modeled: everything handed over escapes, the result is unknown
                for &x in std::iter::once(f).chain(args.iter()).chain(std::iter::once(nt)) {
                    let a = v(self, x);
                    self.escape(&a);
                }
                AV::top()
            }
            Op::NewTarget => AV::top(),
            // exceptions and generators (mir_exc.rs): the caught value and the resumption are unknown
            Op::CatchValue | Op::ResumeKind | Op::ResumeVal => AV::top(),
            Op::DelegateIter(x) => {
                let a = v(self, *x);
                self.escape(&a);
                AV::top()
            }
            Op::DelegateStep(a, b, c) => {
                for &x in [a, b, c] {
                    let y = v(self, x);
                    self.escape(&y);
                }
                AV::top()
            }
            // a global's value (a getter may run) / a new RegExp object: not modeled
            Op::Global(n) => {
                // (a name nothing defines: the read throws a ReferenceError, no value)
                if self.global_absent(n) {
                    return AV::prim(P_UNDEF);
                }
                if n == "Reflect" && !self.opts.seal && !self.reflect_receiver_only(fi, i.dst) {
                    self.flow(NK::Inh(INH_REFLECT), &AV::top()); // Reflect as a value (predict_inh.rs)
                }
                if n == "Object" && !self.opts.seal && self.object_escapes(fi, i.dst) {
                    self.flow(NK::Inh(INH_OBJVAL), &AV::top()); // Object as a value (predict_inh.rs)
                }
                AV::top()
            }
            Op::RegExpLit(..) => AV::top(),
            // its operand, unless that is undefined or null (a TypeError): runs no code
            Op::Prim(Prim::RequireObjectCoercible, xs) => {
                let mut a = v(self, xs[0]);
                a.prim &= !(P_UNDEF | P_NULL);
                if a.top { AV::top() } else { a }
            }
            Op::Prim(Prim::ArgsLen, _) => AV::num(Range::U32),
            Op::Prim(Prim::ArgAt, xs) if xs.len() == 2 => {
                let idx = {
                    let k = v(self, xs[1]);
                    (!k.top && k.objs.is_empty() && k.prim == P_NUM && k.num.int && k.num.lo == k.num.hi && (0.0..8.0).contains(&k.num.lo)).then(|| k.num.lo as u32)
                };
                self.arg_arr_elem(fi, xs[0], idx).unwrap_or_else(AV::top)
            }
            Op::Prim(Prim::ArgElem, xs) if xs.len() == 2 => {
                let kv = v(self, xs[1]);
                self.to_primitive(&kv);
                let clean = self.read(NK::Inh(INH_ALL)).is_empty() && self.read(NK::Inh(INH_NUM)).is_empty();
                let idx = (!kv.top && kv.objs.is_empty() && kv.prim == P_NUM && kv.num.int && kv.num.lo == kv.num.hi && (0.0..8.0).contains(&kv.num.lo)).then(|| kv.num.lo as u32);
                if kv.only_num() && clean
                    && let Some(e) = self.arg_arr_elem(fi, xs[0], idx)
                {
                    e
                } else {
                    if let Some(all_e) = self.arg_arr_elem(fi, xs[0], None) {
                        self.escape(&all_e);
                    }
                    self.escape(&v(self, xs[0]));
                    self.escape(&kv);
                    AV::top()
                }
            }
            Op::Prim(p @ (Prim::ApplyArgs | Prim::ApplyArgsM), xs) if (*p == Prim::ApplyArgs && xs.len() == 3) || (*p == Prim::ApplyArgsM && xs.len() == 4) => {
                let (fv, tv, arr_v) = if *p == Prim::ApplyArgs { (v(self, xs[0]), v(self, xs[1]), xs[2]) } else { (v(self, xs[0]), v(self, xs[2]), xs[3]) };
                let ki = self.key("apply");
                let clean_apply = self.opts.fctor
                    && *p == Prim::ApplyArgs
                    && !fv.top
                    && fv.prim & !(P_UNDEF | P_NULL) == 0
                    && !fv.objs.is_empty()
                    && self.inherited_obj("apply") == (AV::prim(P_UNDEF), false)
                    && fv.objs.iter().all(|&s| {
                        matches!(self.sites[s as usize], SiteKind::Closure(_))
                            && !self.cls.class.contains_key(&s)
                            && self.read(NK::Field(s, ki)).is_empty()
                            && self.read(NK::Dyn(s)).is_empty()
                    });
                if clean_apply && let Some(all_e) = self.arg_arr_elem(fi, arr_v, None) {
                    let mut r = AV::default();
                    for &s in &fv.objs.clone() {
                        let SiteKind::Closure(cf) = self.sites[s as usize] else { unreachable!() };
                        let cnp = self.funcs[cf as usize].nparams as usize;
                        let cnfixed = if self.funcs[cf as usize].rest { cnp.saturating_sub(1) } else { cnp };
                        let carity = self.args_local[cf as usize].as_ref().map_or(0, |(_, a)| *a as usize);
                        let n_pass = cnp.max(cnfixed + carity);
                        let mut cargs = Vec::with_capacity(n_pass);
                        for k in 0..n_pass {
                            cargs.push(self.arg_arr_elem(fi, arr_v, Some(k as u32)).unwrap_or_else(|| all_e.clone()));
                        }
                        let x = self.call_value(&AV::site(s), &cargs, &tv);
                        r.join(&x);
                    }
                    r
                } else {
                    if let Some(all_e) = self.arg_arr_elem(fi, arr_v, None) {
                        self.escape(&all_e);
                    }
                    for &x in xs {
                        self.escape(&v(self, x));
                    }
                    self.unknown_call(&tv, &[], None);
                    AV::top()
                }
            }
            Op::Class(_, xs) | Op::Prim(_, xs) | Op::Native(_, xs) => {
                // `{ ...src }` (predict_copy.rs); the excluded-keys array of a rest pattern is only read
                if let Op::Prim(Prim::CopyDataProperties, _) = &i.op
                    && xs.len() == 3
                    && v(self, xs[2]).objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr))
                    && let Some(r) = self.copy_props(&v(self, xs[0]), &[v(self, xs[1])], false)
                {
                    for s in v(self, xs[2]).objs {
                        self.leak_contents(s);
                    }
                    return r;
                }
                // Known-array spread/append/apply (TSN_V2_SPREAD_PRED=0 off): avoids escaping non-escaping arrays and
                // receivers at `[...a, x]` and `o.m(...a, x)`.
                if spread_pred_on() {
                    match &i.op {
                        Op::Prim(Prim::Append, xs) if xs.len() == 2 => {
                            let arr = v(self, xs[0]);
                            if !arr.top && arr.prim == 0 && !arr.objs.is_empty() && arr.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr)) {
                                let val = v(self, xs[1]);
                                for &s in &arr.objs {
                                    self.mark_tup_dirty(s);
                                    self.flow(NK::Elem(s), &val);
                                    self.ek_gen.insert(s);
                                }
                                return arr;
                            }
                        }
                        Op::Prim(Prim::AppendHole, xs) if xs.len() == 1 => {
                            let arr = v(self, xs[0]);
                            if !arr.top && arr.prim == 0 && !arr.objs.is_empty() && arr.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr)) {
                                for &s in &arr.objs {
                                    self.mark_tup_dirty(s);
                                    self.flow(NK::Elem(s), &AV::prim(P_UNDEF));
                                    self.ek_gen.insert(s);
                                }
                                return arr;
                            }
                        }
                        Op::Prim(Prim::AppendSpread, xs) if xs.len() == 2 => {
                            let arr = v(self, xs[0]);
                            let src = v(self, xs[1]);
                            if !arr.top
                                && arr.prim == 0
                                && !arr.objs.is_empty()
                                && arr.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr))
                                && !src.top
                                && src.prim == 0
                                && !src.objs.is_empty()
                                && src.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr))
                            {
                                let ki_it = self.key("@@iterator");
                                let ki_sit = self.key("Symbol.iterator");
                                let proto_ok = self.read(NK::Inh(INH_ALL)).is_empty()
                                    && self.read(NK::Inh(INH_NUM)).is_empty()
                                    && self.read(NK::Inh(INH_ACC)).is_empty()
                                    && self.read(NK::Inh(ki_it)).is_empty()
                                    && self.read(NK::Inh(ki_it | INH_ACC_BIT)).is_empty()
                                    && self.read(NK::Inh(ki_sit)).is_empty()
                                    && self.read(NK::Inh(ki_sit | INH_ACC_BIT)).is_empty();
                                // Read Elem/Dyn/Field(@@iterator) first so later escape or own-property writes re-enqueue `fi`.
                                let mut el = AV::default();
                                let mut src_clean = proto_ok;
                                for &ss in &src.objs {
                                    el.join(&self.read(NK::Elem(ss)));
                                    let d = self.read(NK::Dyn(ss));
                                    let fi_it = self.read(NK::Field(ss, ki_it));
                                    if self.esc[ss as usize] || self.unsealed[ss as usize] || !d.is_empty() || !fi_it.is_empty() {
                                        src_clean = false;
                                    }
                                }
                                if src_clean {
                                    for &sa in &arr.objs {
                                        self.mark_tup_dirty(sa);
                                        self.flow(NK::Elem(sa), &el);
                                        self.ek_gen.insert(sa);
                                    }
                                    return arr;
                                }
                            }
                        }
                        Op::Prim(Prim::Apply, xs) if xs.len() == 3 => {
                            let fv = v(self, xs[0]);
                            let tv = v(self, xs[1]);
                            let args_arr = v(self, xs[2]);
                            if !args_arr.top
                                && args_arr.prim == 0
                                && !args_arr.objs.is_empty()
                                && args_arr.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr))
                                && !fv.top
                                && fv.prim == 0
                                && !fv.objs.is_empty()
                                && fv.objs.iter().all(|&s| {
                                    matches!(self.sites[s as usize], SiteKind::Closure(c) if !self.lib.by_func.contains_key(&c) && matches!(self.funcs[c as usize].kind, FnKind::Normal | FnKind::Arrow | FnKind::Method))
                                })
                            {
                                let mut el = AV::default();
                                for &sa in &args_arr.objs {
                                    el.join(&self.read(NK::Elem(sa)));
                                    self.ek_gen.insert(sa);
                                }
                                el.join(&AV::prim(P_UNDEF));
                                let max_n = fv
                                    .objs
                                    .iter()
                                    .map(|&s| if let SiteKind::Closure(c) = self.sites[s as usize] { self.funcs[c as usize].nparams as usize } else { 0 })
                                    .max()
                                    .unwrap_or(0);
                                let call_args = vec![el; max_n];
                                return self.call_value(&fv, &call_args, &tv);
                            }
                        }
                        Op::Prim(Prim::GetIterator, xs) if xs.len() == 1 => {
                            let src = v(self, xs[0]);
                            if !src.top
                                && src.prim == 0
                                && !src.objs.is_empty()
                                && src.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr))
                                && let Some(&it_s) = self.site_at.get(&(fi, i.dst))
                                && matches!(self.sites[it_s as usize], SiteKind::ArrIter)
                            {
                                let ki_it = self.key("@@iterator");
                                let mut clean = self.arr_iter_proto_ok();
                                for &ss in &src.objs {
                                    let d = self.read(NK::Dyn(ss));
                                    let fi_it = self.read(NK::Field(ss, ki_it));
                                    if self.esc[ss as usize] || self.unsealed[ss as usize] || !d.is_empty() || !fi_it.is_empty() {
                                        clean = false;
                                    }
                                }
                                if clean {
                                    self.flow(NK::Elem(it_s), &src);
                                    return AV::site(it_s);
                                }
                            }
                        }
                        Op::Prim(Prim::IterNextOrUndef, xs) if xs.len() == 1 => {
                            let it = v(self, xs[0]);
                            if !it.top
                                && it.prim == 0
                                && !it.objs.is_empty()
                                && it.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::ArrIter) && !self.esc[s as usize])
                            {
                                let step = self.destruct_step(fi, xs[0], i.dst);
                                let mut r = AV::default();
                                let mut ok = true;
                                for &its in &it.objs {
                                    let srcs = self.read(NK::Elem(its));
                                    if srcs.top || srcs.prim != 0 || !srcs.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr)) {
                                        ok = false;
                                        break;
                                    }
                                    for &ss in &srcs.objs {
                                        if let Some(k) = step
                                            && k < 4
                                            && let Some(tv) = self.tup_elem(ss, k)
                                        {
                                            r.join(&tv);
                                        } else {
                                            let e = self.read(NK::Elem(ss));
                                            r.join(&e);
                                            r.join(&AV::prim(P_UNDEF));
                                        }
                                    }
                                }
                                if ok {
                                    return r;
                                }
                            }
                        }
                        Op::Prim(Prim::IterStep, xs) if xs.len() == 1 => {
                            let it = v(self, xs[0]);
                            if !it.top
                                && it.prim == 0
                                && !it.objs.is_empty()
                                && it.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::ArrIter) && !self.esc[s as usize])
                            {
                                return AV::prim(P_BOOL);
                            }
                        }
                        Op::Prim(Prim::IterValue, xs) if xs.len() == 1 => {
                            let it = v(self, xs[0]);
                            if !it.top
                                && it.prim == 0
                                && !it.objs.is_empty()
                                && it.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::ArrIter) && !self.esc[s as usize])
                            {
                                let mut r = AV::default();
                                let mut ok = true;
                                for &its in &it.objs {
                                    let srcs = self.read(NK::Elem(its));
                                    if srcs.top || srcs.prim != 0 || !srcs.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::Arr)) {
                                        ok = false;
                                        break;
                                    }
                                    for &ss in &srcs.objs {
                                        let e = self.read(NK::Elem(ss));
                                        r.join(&e);
                                    }
                                }
                                if ok {
                                    return r;
                                }
                            }
                        }
                        Op::Prim(Prim::IterClose | Prim::IterCloseQuiet | Prim::IterSkip, xs) if xs.len() == 1 => {
                            let it = v(self, xs[0]);
                            if !it.top
                                && it.prim == 0
                                && !it.objs.is_empty()
                                && it.objs.iter().all(|&s| matches!(self.sites[s as usize], SiteKind::ArrIter) && !self.esc[s as usize])
                            {
                                return AV::prim(P_UNDEF);
                            }
                        }
                        _ => {}
                    }
                }
                // class definition / private names / destructuring and iteration primitives / built-in module natives: not modeled, run user code
                let avs: Vec<AV> = xs.iter().map(|&x| v(self, x)).collect();
                for a in &avs {
                    self.escape(a);
                }
                if let Op::Prim(Prim::Delete, xs) = &i.op
                    && avs.first().is_some_and(|t| t.objs.iter().any(|s| self.cls.class.contains_key(s)))
                {
                    match self.const_str(fi, xs[1]) {
                        Some(k) => {
                            let ki = self.key(&k);
                            self.flow(NK::Inh(ki | INH_TW_BIT), &AV::top());
                        }
                        None => {
                            // (`cstatic`: a computed-key delete on the class)
                            let cs: Vec<u32> = avs[0].objs.iter().copied().filter(|s| self.cls.class.contains_key(s)).collect();
                            for s in cs {
                                self.flow(NK::Dyn(s), &AV::top());
                            }
                        }
                    }
                }
                if let Some((t, rest)) = avs.split_first() {
                    self.unknown_call(t, rest, None);
                    // `delete o.k` on an unknown object: maybe a built-in's (`delete String.prototype.indexOf`)
                    if let Op::Prim(Prim::Delete, xs) = &i.op
                        && t.top
                    {
                        let k = self.const_str(fi, xs[1]);
                        self.write_unknown(k.as_deref());
                    }
                }
                match self.cls.ta_made.get(&(fi, i.dst)) {
                    Some(&s) => AV::site(s),
                    None => {
                        if let Op::Native(n, _) = &i.op
                            && matches!(n.as_str(), "__tsn2_ta_new" | "__tsn2_ta_view" | "__tsn2_ta_alloc_unsafe" | "__tsn2_buf_from_string")
                            && let Some(nt) = avs.first()
                            && !nt.top
                            && nt.prim == 0
                            && !nt.objs.is_empty()
                            && nt.objs.iter().all(|c| self.cls.inst_of.get(c).is_some_and(|s| self.cls.ta_elems.contains_key(s) || self.cls.dv_sites.contains(s)))
                        {
                            let is_lib = self.funcs[fi as usize].locs.iter().any(|l| l.url.starts_with("tsn:/lib/"));
                            let mut r = AV::default();
                            for c in &nt.objs {
                                let s = if is_lib { self.cls.inst_of[c] } else { self.cls.ta_fresh.get(c).copied().unwrap_or(self.cls.inst_of[c]) };
                                r.join(&AV::site(s));
                            }
                            r
                        } else {
                            AV::top()
                        }
                    }
                }
            }
            Op::CallMethod(o, k, args, _) => {
                let a = v(self, *o);
                let avs: Vec<AV> = args.iter().map(|&x| v(self, x)).collect();
                if self.opts.seal && k == "getPrototypeOf"
                    && avs.first().is_some_and(|v| v.objs.iter().any(|s| self.cls.ta_elems.contains_key(s)))
                    && !initializes_views(&self.funcs[fi as usize])
                {
                    self.flow(NK::Inh(INH_TA_PROTO), &AV::top());
                }
                if self.opts.seal
                    && k == "from"
                    && avs.len() == 1
                    && !a.top
                    && a.prim & !(P_UNDEF | P_NULL) == 0
                    && !a.objs.is_empty()
                    && a.objs.iter().all(|c| self.cls.ta_ctors.contains(c) && self.cls.ta_elems.contains_key(&self.cls.inst_of[c]))
                {
                    let ki = self.key("from");
                    if self.read(NK::Inh(INH_ALL)).is_empty()
                        && self.read(NK::Inh(ki)).is_empty()
                        && self.read(NK::Inh(ki | INH_G_BIT)).is_empty()
                        && self.read(NK::Inh(ki | INH_ACC_BIT)).is_empty()
                    {
                        let src = &avs[0];
                        let is_ta_src = !src.top && src.prim & !(P_UNDEF | P_NULL) == 0 && !src.objs.is_empty() && src.objs.iter().all(|s| self.cls.ta_elems.contains_key(s));
                        let ki_it = self.key("@@iterator");
                        let is_arr_src = !src.top
                            && src.prim & !(P_UNDEF | P_NULL) == 0
                            && !src.objs.is_empty()
                            && self.arr_iter_proto_ok()
                            && src.objs.iter().all(|&s| {
                                matches!(self.sites[s as usize], SiteKind::Arr)
                                    && !self.esc[s as usize]
                                    && !self.unsealed[s as usize]
                                    && self.read(NK::Dyn(s)).is_empty()
                                    && self.read(NK::Field(s, ki_it)).is_empty()
                            });
                        if is_ta_src || is_arr_src {
                            if is_arr_src {
                                for &s in &src.objs {
                                    let e = self.read(NK::Elem(s));
                                    self.to_primitive(&e);
                                }
                            }
                            let is_lib = self.funcs[fi as usize].locs.iter().any(|l| l.url.starts_with("tsn:/lib/"));
                            let mut r = AV::default();
                            for c in &a.objs {
                                let s = if is_lib { self.cls.inst_of[c] } else { self.cls.ta_fresh.get(c).copied().unwrap_or(self.cls.inst_of[c]) };
                                r.join(&AV::site(s));
                            }
                            return r;
                        }
                    }
                }
                if self.opts.seal
                    && !a.top
                    && a.prim & !(P_UNDEF | P_NULL) == 0
                    && !a.objs.is_empty()
                    && a.objs.iter().all(|&s| self.cls.dv_sites.contains(&s) && !self.esc[s as usize])
                    && let Some(&(_, ek)) = natives::DV_GET.iter().find(|d| d.0 == k)
                {
                    let ki = self.key(k);
                    if self.read(NK::Inh(ki)).is_empty()
                        && self.read(NK::Inh(ki | INH_G_BIT)).is_empty()
                        && self.read(NK::Inh(ki | INH_ACC_BIT)).is_empty()
                        && a.objs.iter().all(|&s| self.read(NK::Field(s, ki)).is_empty() && self.read(NK::Dyn(s)).primitive())
                    {
                        if let Some(off) = avs.first() {
                            self.to_primitive(off);
                        }
                        if let Some(r) = ta::dv_elem_av(ek as i64) {
                            return r;
                        }
                    }
                }
                if self.opts.seal
                    && !a.top
                    && a.prim & !(P_UNDEF | P_NULL) == 0
                    && !a.objs.is_empty()
                    && a.objs.iter().all(|&s| self.cls.ta_elems.contains_key(&s))
                    && matches!(k.as_str(), "subarray" | "slice" | "fill" | "copyWithin" | "set" | "indexOf" | "lastIndexOf" | "includes")
                {
                    let ki = self.key(k);
                    let esc_ok = a.objs.iter().all(|&s| !self.esc[s as usize])
                        || (self.read(NK::Inh(INH_DEF_TA)).is_empty()
                            && self.read(NK::Inh(ki | INH_DEF_BIT)).is_empty()
                            && self.read(NK::Inh(INH_LEAK)).is_empty()
                            && self.read(NK::Inh(ki | INH_TW_BIT)).is_empty()
                            && self.read(NK::Inh(INH_TW_OBJ)).is_empty());
                    let intact_k = esc_ok
                        && self.read(NK::Inh(INH_ALL)).is_empty()
                        && self.read(NK::Inh(ki)).is_empty()
                        && self.read(NK::Inh(ki | INH_G_BIT)).is_empty()
                        && self.read(NK::Inh(ki | INH_ACC_BIT)).is_empty()
                        && a.objs.iter().all(|&s| self.read_raw(NK::Field(s, ki)).is_empty() && self.read_raw(NK::Dyn(s)).primitive());
                    if intact_k {
                        match k.as_str() {
                            "subarray" | "slice" => {
                                let kc = self.key("constructor");
                                if self.read(NK::Inh(kc)).is_empty()
                                    && self.read(NK::Inh(kc | INH_G_BIT)).is_empty()
                                    && self.read(NK::Inh(kc | INH_ACC_BIT)).is_empty()
                                    && a.objs.iter().all(|&s| !self.esc[s as usize] || self.read(NK::Inh(kc | INH_DEF_BIT)).is_empty() && self.read(NK::Inh(kc | INH_TW_BIT)).is_empty())
                                    && a.objs.iter().all(|&s| self.read_raw(NK::Field(s, kc)).is_empty())
                                {
                                    for arg in &avs {
                                        self.to_primitive(arg);
                                    }
                                    return AV { objs: a.objs.clone(), ..AV::default() };
                                }
                            }
                            "copyWithin" => {
                                for arg in &avs {
                                    self.to_primitive(arg);
                                }
                                return AV { objs: a.objs.clone(), ..AV::default() };
                            }
                            "fill" => {
                                for (idx, arg) in avs.iter().enumerate() {
                                    if idx == 0 && !arg.top && arg.prim == 0 && !arg.objs.is_empty() && arg.objs.iter().all(|s| self.cls.ta_elems.contains_key(s)) {
                                        continue;
                                    }
                                    self.to_primitive(arg);
                                }
                                return AV { objs: a.objs.clone(), ..AV::default() };
                            }
                            "set" => {
                                if let Some(src) = avs.first()
                                    && !src.top
                                    && src.prim == 0
                                    && !src.objs.is_empty()
                                    && src.objs.iter().all(|s| self.cls.ta_elems.contains_key(s))
                                {
                                    if let Some(off) = avs.get(1) {
                                        self.to_primitive(off);
                                    }
                                    return AV::prim(P_UNDEF);
                                }
                            }
                            "indexOf" | "lastIndexOf" => {
                                for (idx, arg) in avs.iter().enumerate() {
                                    if idx == 0 && !arg.top && arg.prim == 0 && !arg.objs.is_empty() && arg.objs.iter().all(|s| self.cls.ta_elems.contains_key(s)) {
                                        continue;
                                    }
                                    self.to_primitive(arg);
                                }
                                return AV::num(Range::I32);
                            }
                            "includes" => {
                                for (idx, arg) in avs.iter().enumerate() {
                                    if idx == 0 && !arg.top && arg.prim == 0 && !arg.objs.is_empty() && arg.objs.iter().all(|s| self.cls.ta_elems.contains_key(s)) {
                                        continue;
                                    }
                                    self.to_primitive(arg);
                                }
                                return AV::prim(P_BOOL);
                            }
                            _ => {}
                        }
                    }
                }
                if a.top
                    && let Some(r) = self.native_call(fi, *o, k, &avs)
                {
                    // a standard built-in (predict_natives.rs); Math's functions of integers: an integer range
                    if avs.len() <= 2 && self.global_name(fi, *o) == Some("Math") {
                        let quot = if avs.len() == 1 && matches!(k.as_str(), "floor" | "trunc" | "ceil") { natives::div_const(&self.funcs[fi as usize], args[0]).map(|(x, c)| (v(self, x), c)) } else { None };
                        return natives::math_int(k, &avs, quot).unwrap_or(r);
                    }
                    return r;
                }
                if a.top
                    && k == "create"
                    && avs.len() == 1
                    && !avs[0].top
                    && avs[0].prim == P_NULL
                    && avs[0].objs.is_empty()
                    && self.global_name(fi, *o) == Some("Object")
                    && self.gobj_key_fixed("Object", "create")
                    && let Some(&s) = self.site_at.get(&(fi, i.dst))
                    && matches!(self.sites[s as usize], SiteKind::Obj(None, _))
                {
                    self.unseal(s);
                    return AV::site(s);
                }
                if a.top
                    && k == "defineProperty"
                    && let Some(r) = self.define_prop(fi, *o, args, &avs)
                {
                    return r; // (predict_defprop.rs)
                }
                if a.top && k == "set" && avs.first().is_some_and(|t| t.top) && (self.opts.seal || !self.may_be_reflect(fi, *o)) {
                    self.def_known = true; // a Map's / a typed array's set, not Reflect.set (predict_inh.rs)
                    let r = self.call_method(fi, i.dst, &a, k, &avs);
                    self.def_known = false;
                    return r;
                }
                // (closed world: `Object.k(...)` / `Reflect.k(...)` of the intact global, k no defining built-in: that built-in)
                if a.top
                    && self.opts.closed
                    && !DEFINERS.contains(&k.as_str())
                    && let Some(n @ ("Object" | "Reflect")) = self.global_name(fi, *o)
                    && self.global_intact(&n.to_string())
                {
                    self.def_known = true;
                    let r = self.call_method(fi, i.dst, &a, k, &avs);
                    self.def_known = false;
                    return r;
                }
                if a.top && matches!(k.as_str(), "defineProperty" | "set") && avs.first().is_some_and(|t| t.top) && args.len() >= 2 && self.define_known(fi, k == "set", args[0], args[1]) {
                    self.def_known = true; // (read by unknown_call: not "any key")
                    let r = self.call_method(fi, i.dst, &a, k, &avs);
                    self.def_known = false;
                    return r;
                }
                let r = self.call_method(fi, i.dst, &a, k, &avs);
                // `s.charCodeAt(i)` where `i < s.length` holds: a code unit, never NaN (an int32: `(h * 31 + c) | 0` in integers)
                if k == "charCodeAt"
                    && args.len() == 1
                    && r.only_num()
                    && !a.top
                    && a.objs.is_empty()
                    && a.prim & !(P_UNDEF | P_NULL) == P_STR
                    && pspec::mode().int
                    && !pspec::all_off()
                    && self.in_bounds(fi, *o, args[0])
                    && {
                        let ki = self.key("charCodeAt");
                        self.read(NK::Inh(INH_ALL)).is_empty() && self.read(NK::Inh(ki)).is_empty()
                    }
                {
                    return AV::num(Range::new(0.0, 65535.0));
                }
                r
            }
            // the method of the CallMethod that follows, whose transfer is the [[Get]] and the [[Call]]. Its value has no other use;
            // only the effects of the [[Get]] matter, for an argument that never completes
            Op::LoadMethod(o, k) => {
                let a = v(self, *o);
                self.get(&a, k);
                AV::top()
            }
            Op::LoadMethodElem(_, k) => {
                let b = v(self, *k);
                self.to_primitive(&b);
                AV::top()
            }
            Op::CallMethodElem(o, k, args, _) if arr_elem_call(self, &v(self, *o), &v(self, *k)) => {
                // `arr[i](...)` on array sites with a number key: the element read, then a call with `this` = the array
                let (a, kk) = (v(self, *o), v(self, *k));
                let f = self.get_elem(&a, &kk);
                let avs: Vec<AV> = args.iter().map(|&x| v(self, x)).collect();
                self.call_value(&f, &avs, &a)
            }
            Op::CallMethodElem(o, k, args, _) => {
                let (a, kk) = (v(self, *o), v(self, *k));
                self.escape(&a);
                self.escape(&kk);
                let avs: Vec<AV> = args.iter().map(|&x| v(self, x)).collect();
                for b in &avs {
                    self.escape(b);
                }
                if a.top && (kk.top || kk.prim & P_STR != 0) && !self.cw_key(fi, *k) && self.may_name_definer(fi, *k) {
                    if !self.opts.seal {
                        self.flow(NK::Inh(INH_LEAK), &AV::top());
                    } else {
                        self.flow(NK::Inh(INH_DEF_TA), &AV::top());
                    }
                }
                self.unknown_call(&a, &avs, None);
                AV::top()
            }
            Op::NewArr(xs) => {
                let s = self.site_at[&(fi, i.dst)];
                for (idx, &x) in xs.iter().enumerate() {
                    let a = v(self, x);
                    self.flow(NK::Elem(s), &a);
                    if xs.len() <= 4 {
                        self.flow(NK::Meta(s, TUP0 + idx as u8), &a);
                    }
                }
                AV::site(s)
            }
            Op::This => self.read(NK::This(fi)),
        }
    }
    /// ToPrimitive of an object calls its valueOf/toString: treat objects reaching it as reaching unknown code (sound for any
    /// runtime that implements ToPrimitive)
    fn to_primitive(&mut self, a: &AV) {
        if !a.objs.is_empty() {
            let objs: Vec<u32> = a.objs.iter().copied().filter(|&s| !matches!(self.sites[s as usize], SiteKind::Cell | SiteKind::Closure(_))).collect();
            if !objs.is_empty() {
                self.escape(&AV { objs, ..AV::default() });
            }
        }
    }

    /// The value of `x` read in the current block: a number value is narrowed by the branch conditions that hold there
    /// (both sides proven integers: no NaN, so a false comparison says its negation). Monotone: a condition whose
    /// operands stop being proven integers stops narrowing, and a narrowed bound only grows with the other side's range.
    fn refined(&self, fi: u32, x: ValId) -> AV {
        self.refined_on(fi, x, None)
    }
    /// Index `i` of string value `o` is within it in the current block: a branch condition `i < o.length` (or
    /// `o.length > i`) holds there, and `i` is above -1 (ToIntegerOrInfinity of it is at least 0).
    fn in_bounds(&self, fi: u32, o: ValId, i: ValId) -> bool {
        let Some(r) = &self.brefs[fi as usize] else { return false };
        let len_of = |l: ValId| r.lens.get(&l) == Some(&o);
        let below = r.refs[self.cur_blk].iter().any(|&(p, op, q, truth)| truth && ((op == BinOp::Lt && p == i && len_of(q)) || (op == BinOp::Gt && q == i && len_of(p))));
        below && {
            let a = self.refined(fi, i);
            a.only_num() && a.num.int && a.num.lo > -1.0
        }
    }
    fn instanceof_branch_truth(&self, fi: u32, c: ValId) -> Option<bool> {
        let f = &self.funcs[fi as usize];
        let loc = &self.def_loc[fi as usize];
        let (x, y, pol) = instanceof_test_loc(f, loc, c)?;
        let xv = self.vals[fi as usize].get(x as usize).filter(|a| !a.is_empty())?;
        if xv.top {
            return None;
        }
        let yv = self.vals[fi as usize].get(y as usize).filter(|a| !a.is_empty())?;
        let inst = class::closed_fctor_inst(self, yv)?;
        let res = if xv.prim == 0 && xv.objs == [inst] {
            Some(true)
        } else if !xv.objs.contains(&inst) {
            Some(false)
        } else {
            None
        };
        res.map(|b| if pol { b } else { !b })
    }
    /// `refined`, plus `extra` (the condition of the branch whose edge carries the value)
    fn refined_on(&self, fi: u32, x: ValId, extra: Option<BRef>) -> AV {
        let a = &self.vals[fi as usize][x as usize];
        let Some(brefs) = &self.brefs[fi as usize] else {
            return a.clone();
        };
        let refs = &brefs.refs[self.cur_blk];
        if refs.is_empty() && extra.is_none() {
            return a.clone();
        }
        let same_val = |u: ValId, w: ValId| u == w || (brefs.this_vals.contains(&u) && brefs.this_vals.contains(&w));
        // `typeof` tests first: they narrow the kinds (an "undefined" document.all-like object does not exist here: every
        // object's typeof is "object" or "function")
        let mut a = std::borrow::Cow::Borrowed(a);
        for &(p, op, k, truth) in refs.iter().chain(extra.iter()) {
            if op != TYPEOF_REF || !same_val(p, x) || a.is_empty() {
                continue;
            }
            let k = k as u8;
            let n = if truth {
                if a.top { AV { ext: a.ext, ..AV::prim(k) } } else { AV { prim: a.prim & k, num: a.num, ext: a.ext, ..AV::default() } }
            } else if a.top {
                continue;
            } else {
                AV { prim: a.prim & !k, ..(*a).clone() }
            };
            if n.is_empty() {
                continue; // contradiction: the block does not run with these values; keep the sound value
            }
            a = std::borrow::Cow::Owned(n);
        }
        for &(p, op, q, truth) in refs.iter().chain(extra.iter()) {
            if op != BinOp::InstanceOf || !truth || !same_val(p, x) || a.is_empty() {
                continue;
            }
            let qv = &self.vals[fi as usize][q as usize];
            let Some(inst) = class::closed_fctor_inst(self, qv) else { continue };
            let n = if a.top || a.objs.contains(&inst) {
                AV { objs: vec![inst], ext: a.ext, ..AV::default() }
            } else {
                continue;
            };
            a = std::borrow::Cow::Owned(n);
        }
        if !a.only_num() || !a.num.int {
            return a.into_owned();
        }
        let a = a.into_owned();
        let a = &a;
        let mut r = a.num;
        for &(p, op, q, truth) in refs.iter().chain(extra.iter()) {
            if op == TYPEOF_REF {
                continue;
            }
            let (o, flip) = if p == x {
                (q, false)
            } else if q == x {
                (p, true)
            } else {
                continue;
            };
            let ov = &self.vals[fi as usize][o as usize];
            if ov.is_empty() {
                // nothing reached the other side yet: the comparison has not run, so neither has this block (in the solve,
                // empty is bottom; at the fixpoint every value a run computes has a non-empty value). Without this a loop
                // evaluated before its bound flows in (a callee before its callers) counts to Top and never comes back.
                return AV::default();
            }
            if !ov.only_num() || !ov.num.int {
                continue;
            }
            let ro = ov.num;
            use BinOp::*;
            let op = if truth {
                op
            } else {
                match op {
                    Lt => Ge,
                    Le => Gt,
                    Gt => Le,
                    Ge => Lt,
                    _ => continue,
                }
            };
            let op = if flip {
                match op {
                    Lt => Gt,
                    Le => Ge,
                    Gt => Lt,
                    Ge => Le,
                    o => o,
                }
            } else {
                op
            };
            let n = match op {
                Lt => Range { hi: r.hi.min(ro.hi - 1.0), ..r },
                Le => Range { hi: r.hi.min(ro.hi), ..r },
                Gt => Range { lo: r.lo.max(ro.lo + 1.0), ..r },
                Ge => Range { lo: r.lo.max(ro.lo), ..r },
                StrictEq | LooseEq => Range { lo: r.lo.max(ro.lo), hi: r.hi.min(ro.hi), ..r },
                _ => continue,
            };
            if n.lo > n.hi {
                return a.clone(); // contradiction: the block is unreachable with these values; keep the sound value
            }
            r = n;
        }
        if r == a.num {
            return a.clone();
        }
        let mut b = a.clone();
        b.num = r;
        b
    }

    fn eval(&mut self, fi: u32) {
        // a function nothing calls yet does not run: what its body would do to other code's facts does not happen. The
        // first call queues it (`flow` of its `this`)
        if self.dry.is_none() && reach::never_called(self, fi) {
            return;
        }
        self.cur = fi;
        let funcs = self.funcs;
        let f = &funcs[fi as usize];
        let order = self.rpos[fi as usize].take().unwrap_or_else(|| super::lir::rpo(f));
        if self.opts.narrow && self.brefs[fi as usize].is_none() {
            self.brefs[fi as usize] = Some(block_refs(f, &order));
        }
        // branch pruning: blocks entered so far in this evaluation (the entry, then the targets of the edges taken). The
        // facts only grow, so what a later evaluation enters only grows too; values computed in an earlier one stay
        let prune = self.opts.prune && self.dry.is_none();
        let mut entered = vec![!prune; f.blocks.len()];
        if !entered.is_empty() {
            entered[0] = true;
        }
        loop {
            let mut changed = false;
            for &bi in &order {
                if !entered[bi] {
                    continue;
                }
                let b = &f.blocks[bi];
                self.cur_blk = bi;
                self.work += b.insts.len() as u64 + 1;
                for i in &b.insts {
                    // strict in "no value yet": an operand that has no value means the instruction has not run (its
                    // operands dominate it), so it produces nothing and has no effect. This makes every transfer function
                    // monotone (they are not at ∅: `num_of(∅)` is any number), so the fixpoint is the least one whatever
                    // the worklist order (design §3.4 rule 5; docs/REPORT-v2pi.md §14)
                    if any_operand(&i.op, |x| self.vals[fi as usize][x as usize].is_empty()) {
                        continue;
                    }
                    let mut r = self.transfer(fi, i);
                    if r.top
                        && let Op::GetProp(o, _) | Op::GetElem(o, _) | Op::CallMethod(o, ..) | Op::CallMethodElem(o, ..) | Op::Call(o, ..) = &i.op
                    {
                        r.ext |= self.vals[fi as usize][*o as usize].ext;
                    }
                    let tested = r.top && self.tested_value(fi, i.dst); // (predict_ro.rs)
                    if tested {
                        self.vals[fi as usize][i.dst as usize].objs.clear();
                    }
                    if r.top && !r.objs.is_empty() && (tested || self.unread[fi as usize].get(i.dst as usize).copied().unwrap_or(false)) {
                        // a Top value nothing reads: the sites in it go nowhere (an ES module's snapshot of a CommonJS export no
                        // module imports, `module.exports.toString`: Top as Object.prototype's key, whose own function escaped
                        // with it, and with that function's parameters everything the program passed it)
                        r.objs.clear();
                    }
                    let mut t = std::mem::take(&mut self.vals[fi as usize][i.dst as usize]);
                    let ro_at = match i.op {
                        Op::Param(n) => Some(n),
                        Op::EnvVal(n) => Some(self.funcs[fi as usize].nparams + n),
                        _ => self.ro_alias.get(fi as usize).and_then(|a| a.get(&i.dst)).copied(),
                    };
                    if let Some(n) = ro_at
                        && r.top
                        && let Some(d) = self.ro_div.get(&(fi, n))
                    {
                        t.objs.retain(|s| !d.contains(s)); // (kept out of the parameter: `flow`)
                    }
                    changed |= self.store(&mut t, &r);
                    self.vals[fi as usize][i.dst as usize] = t;
                    if r.top {
                        self.cur_dst = i.dst;
                        self.proto_check(fi, i);
                        self.integ_value_read(fi, i);
                    }
                }
                self.cur_dst = ValId::MAX;
                // the branch's own condition holds for the values its edges carry
                let cond = self.brefs[fi as usize].as_ref().and_then(|r| r.cond[bi]);
                let edge = |g: &mut G, t: u32, args: &[ValId]| {
                    let mut ch = false;
                    let extra = match (&b.term, cond) {
                        (Term::Branch(_, bt, _, be, _), Some((x, op, y, pol))) if bt != be && mir::edges(b).iter().filter(|(u, _)| *u == t).count() == 1 => {
                            if t == *bt {
                                Some((x, op, y, pol))
                            } else if t == *be {
                                Some((x, op, y, !pol))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    for (k, &a) in args.iter().enumerate() {
                        let p = f.blocks[t as usize].params[k];
                        let x = g.refined_on(fi, a, extra);
                        let mut y = std::mem::take(&mut g.vals[fi as usize][p as usize]);
                        ch |= g.store(&mut y, &x);
                        g.vals[fi as usize][p as usize] = y;
                    }
                    ch
                };
                // normal, exception and resume edges (handler parameters get the values live at the throw); a branch the
                // solve decides enters one side only
                let skip = match &b.term {
                    Term::Branch(c, bt, _, be, _) if prune && bt != be => match branch_truth_loc(&self.vals[fi as usize], &self.sites, f, &self.def_loc[fi as usize], *c, 0)
                        .or_else(|| self.instanceof_branch_truth(fi, *c))
                    {
                        Some(true) => Some(*be),
                        Some(false) => Some(*bt),
                        None => None,
                    },
                    _ => None,
                };
                // a condition nothing has reached yet (no fact at all: its operands are still to be computed, e.g. a module
                // variable read before the solve met its store) takes neither edge: entering both now would keep the arm
                // the facts rule out a moment later (an entered block stays entered)
                let wait = prune && matches!(&b.term, Term::Branch(c, bt, _, be, _) if bt != be && self.vals[fi as usize][*c as usize].is_empty());
                let edges = mir::edges(b);
                for (k, (t, a)) in edges.into_iter().enumerate() {
                    // (the branch's two edges are the first two; exception edges are never skipped)
                    if k < 2 && (wait || skip == Some(t)) && matches!(b.term, Term::Branch(..)) {
                        continue;
                    }
                    if !entered[t as usize] {
                        entered[t as usize] = true;
                        changed = true;
                    }
                    changed |= edge(self, t, a);
                }
                match &b.term {
                    Term::Return(x) if is_gen(f) => {
                        // a generator / async function's completion value goes to its iterator / promise
                        let a = self.vals[fi as usize][*x as usize].clone();
                        self.escape(&a);
                        self.flow(NK::Ret(fi), &AV::top());
                    }
                    Term::Return(x) => {
                        let mut a = self.vals[fi as usize][*x as usize].clone();
                        if self.rets[fi as usize].is_some() && !a.objs.is_empty() {
                            // (it returns its parameter: callers get their argument back, `call_fn`; the node only says
                            // what kind the result is, and the sites stay out of it)
                            a.objs.clear();
                            a.top = true;
                        }
                        self.flow(NK::Ret(fi), &a);
                    }
                    // thrown, yielded and awaited values leave the function (a handler reads them as CatchValue: unknown)
                    Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } => {
                        let a = self.vals[fi as usize][*x as usize].clone();
                        self.escape(&a);
                        if is_gen(f) {
                            self.flow(NK::Ret(fi), &AV::top());
                        }
                    }
                    _ => {}
                }
            }
            if !changed {
                break;
            }
        }
        self.rpos[fi as usize] = Some(order);
    }

    /// Run the worklist to the fixpoint; false when the work budget ran out first (the facts are then incomplete).
    fn solve(&mut self) -> bool {
        // every function that is called already is evaluated (the others return at once: `eval`)
        let n = self.funcs.len() as u32;
        match worklist_order() {
            Order::Rev | Order::Fifo => (0..n).for_each(|f| self.enqueue(f)),
            Order::Default => (0..n).rev().for_each(|f| self.enqueue(f)),
        }
        self.run()
    }
    /// Run the worklist (what is queued) to the fixpoint; false when the work budget ran out first.
    /// The order is fixed (last queued first; functions are numbered in module order, then source order), so the result
    /// is a function of the program, whatever the thread count (§3.4 rule 5; `worklist_order` for the diagnostic orders).
    fn run(&mut self) -> bool {
        if worklist_order() == Order::Fifo {
            let mut head = 0;
            while head < self.queue.len() {
                let f = self.queue[head];
                head += 1;
                self.queued[f as usize] = false;
                if self.work > self.budget {
                    self.queue.drain(..head);
                    return false;
                }
                self.eval(f);
            }
            self.queue.clear();
            self.fill_unused();
            return true;
        }
        while let Some(f) = self.queue.pop() {
            self.queued[f as usize] = false;
            if self.work > self.budget {
                return false;
            }
            self.eval(f);
        }
        self.fill_unused();
        true
    }
}

#[inline]
fn inst_at<'a>(f: &'a mir::Func, loc: &[(u32, u32)], v: ValId) -> Option<&'a mir::Inst> {
    let &(bi, ii) = loc.get(v as usize)?;
    if bi == u32::MAX {
        None
    } else {
        Some(&f.blocks[bi as usize].insts[ii as usize])
    }
}

fn branch_truth_loc(vals: &[AV], sites: &[SiteKind], f: &mir::Func, loc: &[(u32, u32)], c: ValId, depth: u32) -> Option<bool> {
    let av = |v: ValId| vals.get(v as usize).filter(|a| !a.is_empty());
    let cv = av(c)?;
    if cv.top || depth > 8 {
        return None;
    }
    if cv.prim == 0 && !cv.objs.is_empty() {
        return Some(true);
    }
    if cv.objs.is_empty() && cv.prim & !(P_UNDEF | P_NULL) == 0 {
        return Some(false);
    }
    match inst_at(f, loc, c).map(|i| &i.op) {
        Some(Op::Const(mir::Const::Bool(b))) => Some(*b),
        Some(Op::Truthy(x)) => branch_truth_loc(vals, sites, f, loc, *x, depth + 1),
        Some(Op::Unary(UnOp::Not, x)) => branch_truth_loc(vals, sites, f, loc, *x, depth + 1).map(|b| !b),
        Some(Op::Bin(op @ (BinOp::StrictEq | BinOp::StrictNe | BinOp::LooseEq | BinOp::LooseNe), x, y)) => {
            if let Some(eq) = typeof_truth_loc(vals, sites, f, loc, *x, *y).or_else(|| typeof_truth_loc(vals, sites, f, loc, *y, *x)) {
                return Some(if matches!(op, BinOp::StrictEq | BinOp::LooseEq) { eq } else { !eq });
            }
            let (a, b) = (av(*x)?, av(*y)?);
            let loose = matches!(op, BinOp::LooseEq | BinOp::LooseNe);
            let eq = nullish_eq(a, b, loose).or_else(|| nullish_eq(b, a, loose))?;
            Some(if matches!(op, BinOp::StrictEq | BinOp::LooseEq) { eq } else { !eq })
        }
        _ => None,
    }
}

fn typeof_truth_loc(vals: &[AV], sites: &[SiteKind], f: &mir::Func, loc: &[(u32, u32)], t: ValId, k: ValId) -> Option<bool> {
    let Some(Op::Unary(UnOp::Typeof, v)) = inst_at(f, loc, t).map(|i| &i.op) else { return None };
    let Some(Op::Const(mir::Const::Str(name))) = inst_at(f, loc, k).map(|i| &i.op) else { return None };
    let a = vals.get(*v as usize).filter(|a| !a.is_empty() && !a.top)?;
    let prim = a.prim & P_ALL;
    let bit = match name.as_str() {
        "function" => {
            if prim == 0 && !a.objs.is_empty() && a.objs.iter().all(|&s| matches!(sites.get(s as usize), Some(SiteKind::Closure(_)))) {
                return Some(true);
            }
            return if a.objs.is_empty() { Some(false) } else { None };
        }
        "object" => return if a.objs.is_empty() && prim & P_NULL == 0 { Some(false) } else { None },
        "string" => P_STR,
        "number" => P_NUM,
        "boolean" => P_BOOL,
        "undefined" => P_UNDEF,
        "bigint" => P_BIG,
        _ => return None,
    };
    if a.objs.is_empty() && prim == bit {
        Some(true)
    } else if prim & bit == 0 {
        Some(false)
    } else {
        None
    }
}

fn instanceof_test_loc(f: &mir::Func, loc: &[(u32, u32)], mut c: ValId) -> Option<(ValId, ValId, bool)> {
    let mut pol = true;
    for _ in 0..4 {
        match inst_at(f, loc, c).map(|i| &i.op) {
            Some(Op::Truthy(x)) => c = *x,
            Some(Op::Unary(UnOp::Not, x)) => {
                pol = !pol;
                c = *x;
            }
            Some(Op::Bin(BinOp::InstanceOf, x, y)) => return Some((*x, *y, pol)),
            _ => return None,
        }
    }
    None
}

/// `a === b` (`a == b` when loose) decided by kinds when `a` is only undefined / null.
fn nullish_eq(a: &AV, b: &AV, loose: bool) -> Option<bool> {
    const N: u8 = P_UNDEF | P_NULL;
    if a.top || !a.objs.is_empty() || a.prim == 0 || a.prim & !N != 0 || b.top {
        return None;
    }
    // b can be neither undefined nor null: never equal (objects are not undefined; no document.all here)
    if b.prim & N == 0 {
        return Some(false);
    }
    let b_only_nullish = b.objs.is_empty() && b.prim & !N == 0;
    if loose {
        return if b_only_nullish { Some(true) } else { None };
    }
    // strict: equal when both are the same single kind
    if b_only_nullish && a.prim == b.prim && (a.prim == P_UNDEF || a.prim == P_NULL) {
        return Some(true);
    }
    if b_only_nullish && a.prim & b.prim == 0 {
        return Some(false);
    }
    None
}

/// The worklist order. `Default` is the only one builds use. `TSN_V2_PREDICT_ORDER=rev` (the initial pass from the last
/// function) or `fifo` (first queued first, from the first function) are diagnostics: they measure how much the facts
/// depend on the evaluation order (docs/REPORT-v2pi.md §14; tools/v2-predict-order.sh).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Default,
    Rev,
    Fifo,
}

fn worklist_order() -> Order {
    static O: std::sync::OnceLock<Order> = std::sync::OnceLock::new();
    *O.get_or_init(|| match std::env::var("TSN_V2_PREDICT_ORDER").as_deref() {
        Ok("rev") => Order::Rev,
        Ok("fifo") => Order::Fifo,
        _ => Order::Default,
    })
}

/// Work budget of the whole-program solve, in evaluated instructions per MIR instruction (`predict`).
const BUDGET_PER_INST: u64 = 64;

fn num_of(a: &AV) -> Range {
    if a.only_num() {
        a.num
    } else if a.prim == P_BOOL && a.primitive() {
        Range::new(0.0, 1.0)
    } else {
        Range::ANY
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// module variables: which loads can never see the value before initialization

/// Call-like instructions: user code (other functions) may run.
fn may_run_code(op: &Op) -> bool {
    matches!(op, Op::CallDirect(..) | Op::EvalMods(..) | Op::Call(..) | Op::Construct(..) | Op::CallMethod(..) | Op::CallMethodElem(..) | Op::Bin(BinOp::InstanceOf | BinOp::In, ..) | Op::Class(..) | Op::Prim(..) | Op::Native(..) | Op::Global(_) | Op::DelegateIter(_) | Op::DelegateStep(..))
}

/// A generator / async function: its [[Call]] returns an iterator or a promise, the body runs as a resumable machine.
fn is_gen(f: &mir::Func) -> bool {
    !matches!(f.gk, super::hir::GenKind::None)
}

/// For one module init function: the module variables stored before any code can run (must-analysis over its CFG), and per
/// block the variables definitely stored at entry.
fn early_stores(f: &mir::Func) -> (FxHashSet<DeclId>, Vec<Option<FxHashSet<DeclId>>>) {
    let n = f.blocks.len();
    let mut at_entry: Vec<Option<FxHashSet<DeclId>>> = vec![None; n];
    at_entry[0] = Some(FxHashSet::default());
    let order = super::lir::rpo(f);
    let mut at_calls: Option<FxHashSet<DeclId>>; // intersection of the stored sets at every call
    loop {
        let mut changed = false;
        at_calls = None;
        for &bi in &order {
            let Some(mut s) = at_entry[bi].clone() else { continue };
            let mut exc_out: Vec<(u32, FxHashSet<DeclId>)> = Vec::new();
            for i in &f.blocks[bi].insts {
                // an exception edge leaves with what was stored before the instruction
                if let mir::Exc::To(h, _) = &i.exc {
                    exc_out.push((*h, s.clone()));
                }
                if may_run_code(&i.op) {
                    at_calls = Some(match at_calls {
                        None => s.clone(),
                        Some(c) => c.intersection(&s).copied().collect(),
                    });
                }
                if let Op::StoreModVar(d, _) = i.op {
                    s.insert(d);
                }
            }
            if matches!(f.blocks[bi].term, Term::Await { .. } | Term::Yield { .. }) {
                at_calls = Some(match at_calls {
                    None => s.clone(),
                    Some(c) => c.intersection(&s).copied().collect(),
                });
            }
            let exc_ts: FxHashSet<u32> = exc_out.iter().map(|e| e.0).collect();
            let mut succ: Vec<(u32, FxHashSet<DeclId>)> = mir::edges(&f.blocks[bi]).into_iter().filter(|(t, _)| !exc_ts.contains(t)).map(|(t, _)| (t, s.clone())).collect();
            succ.extend(exc_out);
            for (t, s) in succ {
                let nw = match &at_entry[t as usize] {
                    None => s.clone(),
                    Some(o) => o.intersection(&s).copied().collect(),
                };
                if at_entry[t as usize].as_ref() != Some(&nw) {
                    at_entry[t as usize] = Some(nw);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // with no call at all, everything stored by the end counts (no other code runs during this init)
    let early = match at_calls {
        Some(c) => c,
        None => f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| if let Op::StoreModVar(d, _) = i.op { Some(d) } else { None }).collect(),
    };
    (early, at_entry)
}

// ---------------------------------------------------------------------------------------------------------------------
// dominators and local integer ranges

/// A branch condition `x OP y` known to be `truth` (OP: < <= > >= === ==).
type BRef = (ValId, BinOp, ValId, bool);
/// the operator of a BRef that is a `typeof` test: (value, TYPEOF_REF, primitive kinds (P_* bits) as a ValId, whether the
/// value has one of them) — `in` never appears in a BRef otherwise
const TYPEOF_REF: BinOp = BinOp::In;

/// `typeof x === "<kind>"` / `!==` / `==` / `!=` (either side): (x, the kind's P_* bits, whether true means "is that kind");
/// the primitive kinds only (not "object" / "function": objects carry sites)
fn typeof_test(def: &[Option<&mir::Inst>], c: ValId) -> Option<(ValId, u8, bool)> {
    let Some(Op::Bin(op, a, b)) = def[c as usize].map(|i| &i.op) else { return None };
    let eq = match op {
        BinOp::StrictEq | BinOp::LooseEq => true,
        BinOp::StrictNe | BinOp::LooseNe => false,
        _ => return None,
    };
    let side = |t: ValId, k: ValId| -> Option<(ValId, u8)> {
        let Some(Op::Unary(UnOp::Typeof, x)) = def[t as usize].map(|i| &i.op) else { return None };
        let Some(Op::Const(Const::Str(s))) = def[k as usize].map(|i| &i.op) else { return None };
        let kinds = match s.as_str() {
            "string" => P_STR,
            "number" => P_NUM,
            "boolean" => P_BOOL,
            "undefined" => P_UNDEF,
            "bigint" => P_BIG,
            _ => return None,
        };
        Some((*x, kinds))
    };
    let (x, k) = side(*a, *b).or_else(|| side(*b, *a))?;
    Some((x, k, eq))
}

/// Branch condition `x instanceof y` (optionally wrapped in `Truthy` / `!`): returns `(x, y, polarity)`.
fn instanceof_test(def: &[Option<&mir::Inst>], mut c: ValId) -> Option<(ValId, ValId, bool)> {
    let mut pol = true;
    for _ in 0..4 {
        match def.get(c as usize).copied().flatten().map(|i| &i.op)? {
            Op::Truthy(inner) => c = *inner,
            Op::Unary(UnOp::Not, inner) => {
                pol = !pol;
                c = *inner;
            }
            Op::Bin(BinOp::InstanceOf, x, y) => return Some((*x, *y, pol)),
            _ => return None,
        }
    }
    None
}

/// Per block: the branch conditions that hold on entry, and the comparison its own branch tests.
#[derive(Clone)]
struct BlockRefs {
    refs: Vec<Vec<BRef>>,
    cond: Vec<Option<(ValId, BinOp, ValId, bool)>>,
    /// `o.length` values: value → o (`in_bounds`)
    lens: FxHashMap<ValId, ValId>,
    /// all `Op::This` destination values of the function (`refined_on`)
    this_vals: FxHashSet<ValId>,
}

/// Per block, the branch conditions that hold on entry: those of the branches whose taken edge is the only way into a block
/// on its dominator chain (the nearest 16).
fn block_refs(f: &mir::Func, order: &[usize]) -> BlockRefs {
    let preds = preds_of(f);
    let idom = idoms(f, order, &preds);
    let n = f.tys.len();
    let mut def: Vec<Option<&mir::Inst>> = vec![None; n];
    for b in &f.blocks {
        for i in &b.insts {
            def[i.dst as usize] = Some(i);
        }
    }
    let mut own: Vec<Vec<BRef>> = vec![Vec::new(); f.blocks.len()];
    let mut cond = vec![None; f.blocks.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        if let Term::Branch(c, t, _, e, _) = &b.term {
            if t == e {
                continue;
            }
            if let Some((x, kinds, eq)) = typeof_test(&def, *c).filter(|_| pspec::tynarrow()) {
                // `typeof x === "string"` (!==, ==, !=): (x, TYPEOF_REF, kinds, holds) — `refined_on`
                if preds[*t as usize].len() == 1 {
                    own[*t as usize].push((x, TYPEOF_REF, kinds as ValId, eq));
                }
                if preds[*e as usize].len() == 1 {
                    own[*e as usize].push((x, TYPEOF_REF, kinds as ValId, !eq));
                }
                continue;
            }
            if let Some((x, y, pol)) = instanceof_test(&def, *c) {
                cond[bi] = Some((x, BinOp::InstanceOf, y, pol));
                if preds[*t as usize].len() == 1 {
                    own[*t as usize].push((x, BinOp::InstanceOf, y, pol));
                }
                if preds[*e as usize].len() == 1 {
                    own[*e as usize].push((x, BinOp::InstanceOf, y, !pol));
                }
                continue;
            }
            if let Some(Op::Bin(op @ (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::StrictEq | BinOp::LooseEq), x, y)) = def[*c as usize].map(|i| &i.op) {
                cond[bi] = Some((*x, *op, *y, true));
                if preds[*t as usize].len() == 1 {
                    own[*t as usize].push((*x, *op, *y, true));
                }
                if preds[*e as usize].len() == 1 {
                    own[*e as usize].push((*x, *op, *y, false));
                }
            }
        }
    }
    let mut out: Vec<Vec<BRef>> = vec![Vec::new(); f.blocks.len()];
    for &b in order {
        let mut v = match idom[b] {
            Some(d) if d != b => out[d].clone(),
            _ => Vec::new(),
        };
        v.extend(own[b].iter().copied());
        if v.len() > 16 {
            v.drain(..v.len() - 16);
        }
        out[b] = v;
    }
    let lens = f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| if let Op::GetProp(o, k) = &i.op && k == "length" { Some((i.dst, *o)) } else { None }).collect();
    let this_vals = f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| matches!(i.op, Op::This).then_some(i.dst)).collect();
    BlockRefs { refs: out, cond, lens, this_vals }
}

/// The dominator tree of a function's blocks.
pub struct Dom(Vec<Option<usize>>);

impl Dom {
    pub fn new(f: &mir::Func) -> Dom {
        Dom(idoms(f, &super::lir::rpo(f), &preds_of(f)))
    }
    /// block `a` is on every way to block `b` (an unreachable one: no)
    pub fn dominates(&self, a: usize, mut b: usize) -> bool {
        loop {
            if a == b {
                return self.0[b].is_some();
            }
            match self.0[b] {
                Some(d) if d != b => b = d,
                _ => return false,
            }
        }
    }
}

fn preds_of(f: &mir::Func) -> Vec<Vec<usize>> {
    let mut p = vec![Vec::new(); f.blocks.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (t, _) in mir::edges(b) {
            if !p[t as usize].contains(&bi) {
                p[t as usize].push(bi);
            }
        }
    }
    p
}

/// Immediate dominators (Cooper, Harvey, Kennedy, "A Simple, Fast Dominance Algorithm"); unreachable blocks: None.
fn idoms(f: &mir::Func, order: &[usize], preds: &[Vec<usize>]) -> Vec<Option<usize>> {
    let n = f.blocks.len();
    let mut po = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        po[b] = order.len() - i; // larger = earlier in RPO
    }
    let reach: Vec<bool> = {
        // order lists unreachable blocks last, but they have no RPO meaning: recompute reachability
        let mut r = vec![false; n];
        let mut st = vec![0usize];
        r[0] = true;
        while let Some(b) = st.pop() {
            for (t, _) in mir::edges(&f.blocks[b]) {
                if !r[t as usize] {
                    r[t as usize] = true;
                    st.push(t as usize);
                }
            }
        }
        r
    };
    let mut idom: Vec<Option<usize>> = vec![None; n];
    idom[0] = Some(0);
    loop {
        let mut changed = false;
        for &b in order.iter().filter(|&&b| b != 0 && reach[b]) {
            let mut new: Option<usize> = None;
            for &p in &preds[b] {
                if !reach[p] || idom[p].is_none() {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut c = p;
                        while a != c {
                            while po[a] < po[c] {
                                a = idom[a].unwrap();
                            }
                            while po[c] < po[a] {
                                c = idom[c].unwrap();
                            }
                        }
                        a
                    }
                });
            }
            if new.is_some() && idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    idom
}

/// Narrow the ranges of compared values by what a taken branch says (x OP y is `truth`).
fn apply_refs(active: &mut FxHashMap<ValId, Range>, refs: &[(ValId, BinOp, ValId, bool)], r: &[Option<Range>]) {
    for &(x, op, y, truth) in refs {
            let get = |v: ValId, act: &FxHashMap<ValId, Range>| act.get(&v).copied().or(r[v as usize]).unwrap_or(Range::ANY);
            let (rx, ry) = (get(x, &active), get(y, &active));
            if !(rx.int && ry.int) && !truth {
                continue; // NaN: a false comparison says nothing
            }
            // normalize to x OP y being true
            let op = if truth {
                op
            } else {
                match op {
                    BinOp::Lt => BinOp::Ge,
                    BinOp::Le => BinOp::Gt,
                    BinOp::Gt => BinOp::Le,
                    BinOp::Ge => BinOp::Lt,
                    _ => continue, // x !== y: nothing
                }
            };
            let (nx, ny) = match op {
                BinOp::Lt if ry.int => (Range { hi: rx.hi.min(ry.hi - 1.0), ..rx }, Range { lo: ry.lo.max(rx.lo + 1.0), ..ry }),
                BinOp::Le if ry.int => (Range { hi: rx.hi.min(ry.hi), ..rx }, Range { lo: ry.lo.max(rx.lo), ..ry }),
                BinOp::Gt if ry.int => (Range { lo: rx.lo.max(ry.lo + 1.0), ..rx }, Range { hi: ry.hi.min(rx.hi - 1.0), ..ry }),
                BinOp::Ge if ry.int => (Range { lo: rx.lo.max(ry.lo), ..rx }, Range { hi: ry.hi.min(rx.hi), ..ry }),
                BinOp::StrictEq | BinOp::LooseEq => (Range::meet(rx, ry), Range::meet(ry, rx)),
                _ => continue,
            };
            if rx.int && nx.lo <= nx.hi {
                active.insert(x, nx);
            }
            if ry.int && ny.lo <= ny.hi {
                active.insert(y, ny);
            }
    }
}

/// Local ranges of the function's number values. `avs`: the solved abstract values (ranges of values the function does not
/// compute: parameters, loads, call results).
fn local_ranges(f: &mir::Func, avs: &[AV]) -> Vec<Range> {
    let order = super::lir::rpo(f);
    let preds = preds_of(f);
    let idom = idoms(f, &order, &preds);
    let n = f.tys.len();
    let is_num = |v: ValId| f.tys[v as usize] == MTy::F64 || avs[v as usize].only_num();
    // definitions: value → instruction
    let mut def: Vec<Option<&mir::Inst>> = vec![None; n];
    for b in &f.blocks {
        for i in &b.insts {
            def[i.dst as usize] = Some(i);
        }
    }
    // trivial block parameters (all incoming values are one value, or the parameter itself through copies): the same value.
    // Loop-invariant values carried around loops this way would otherwise be widened with the loop's counters.
    let mut alias: Vec<ValId> = (0..n as ValId).collect();
    {
        let mut inc: Vec<(ValId, Vec<ValId>)> = Vec::new();
        let mut at: FxHashMap<ValId, usize> = FxHashMap::default();
        for b in &f.blocks {
            for (t, args) in mir::edges(b) {
                for (k, &a) in args.iter().enumerate() {
                    let p = f.blocks[t as usize].params[k];
                    let ix = *at.entry(p).or_insert_with(|| {
                        inc.push((p, Vec::new()));
                        inc.len() - 1
                    });
                    inc[ix].1.push(a);
                }
            }
        }
        fn find(alias: &[ValId], mut v: ValId) -> ValId {
            while alias[v as usize] != v {
                v = alias[v as usize];
            }
            v
        }
        loop {
            let mut changed = false;
            for (p, args) in &inc {
                if alias[*p as usize] != *p {
                    continue;
                }
                let mut uniq = None;
                let mut ok = true;
                for &a in args {
                    let a = find(&alias, a);
                    if a == *p {
                        continue;
                    }
                    match uniq {
                        None => uniq = Some(a),
                        Some(u) if u == a => {}
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                if let (true, Some(u)) = (ok, uniq) {
                    alias[*p as usize] = u;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for v in 0..n {
            alias[v] = find(&alias, v as ValId);
        }
    }
    let al = |v: ValId| alias[v as usize];
    // loop heads: blocks with a predecessor at or after them in reverse postorder (only their parameters are widened)
    let mut pos = vec![usize::MAX; f.blocks.len()];
    for (i, &b) in order.iter().enumerate() {
        pos[b] = i;
    }
    let head: Vec<bool> = (0..f.blocks.len()).map(|b| preds[b].iter().any(|&p| pos[p] >= pos[b])).collect();
    // refinements that hold on entry to a block from its (only) predecessor's branch
    let mut refine: Vec<Vec<(ValId, BinOp, ValId, bool)>> = vec![Vec::new(); f.blocks.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        if let Term::Branch(c, t, _, e, _) = &b.term {
            if t == e {
                continue;
            }
            if let Some(Op::Bin(op @ (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::StrictEq | BinOp::LooseEq), x, y)) = def[*c as usize].map(|i| &i.op) {
                if is_num(*x) && is_num(*y) {
                    if preds[*t as usize].len() == 1 {
                        refine[*t as usize].push((al(*x), *op, al(*y), true));
                    }
                    if preds[*e as usize].len() == 1 {
                        refine[*e as usize].push((al(*x), *op, al(*y), false));
                    }
                }
            }
            let _ = bi;
        }
    }
    let mut r: Vec<Option<Range>> = vec![None; n];
    let base = |v: ValId| -> Range { if avs[v as usize].only_num() { avs[v as usize].num } else { Range::ANY } };
    let mut grow: Vec<u8> = vec![0; n];
    for _pass in 0..40 {
        let mut changed = false;
        for &bi in &order {
            if bi != 0 && idom[bi].is_none() {
                continue;
            }
            // active refinements: from the dominator chain
            let mut active: FxHashMap<ValId, Range> = FxHashMap::default();
            let mut chain = Vec::new();
            let mut d = bi;
            loop {
                chain.push(d);
                match idom[d] {
                    Some(p) if p != d => d = p,
                    _ => break,
                }
            }
            for &cb in chain.iter().rev() {
                apply_refs(&mut active, &refine[cb], &r);
            }
            let get = |v: ValId, r: &Vec<Option<Range>>| {
                let v = al(v);
                active.get(&v).copied().or(r[v as usize])
            };
            let b = &f.blocks[bi];
            for i in &b.insts {
                if !is_num(i.dst) {
                    continue;
                }
                let val = match &i.op {
                    Op::Const(Const::Num(c)) => Some(Range::exact(*c)),
                    Op::Bin(op, x, y) if is_num(*x) && is_num(*y) => match (get(*x, &r), get(*y, &r)) {
                        (Some(a), Some(b)) => Some(range_bin(*op, a, b)),
                        _ => None, // operand not computed yet (loop): later pass
                    },
                    Op::Bin(op, x, y) if !matches!(op, BinOp::Add) => {
                        let a = if is_num(*x) { get(*x, &r) } else { Some(Range::ANY) };
                        let bb = if is_num(*y) { get(*y, &r) } else { Some(Range::ANY) };
                        match (a, bb) {
                            (Some(a), Some(b)) => Some(range_bin(*op, a, b)),
                            _ => None,
                        }
                    }
                    Op::TypeChk(_, c) if c.kind == super::types::Kind::Assume && c.desc == "i" => Some(Range::I32),
                    Op::TypeChk(x, c) if !c.mode.debug() && is_num(*x) => get(*x, &r),
                    Op::ToNum(x) | Op::Unary(UnOp::Plus, x) if is_num(*x) => get(*x, &r),
                    Op::Unary(UnOp::Neg, x) if is_num(*x) => get(*x, &r).map(|a| if a.int && (a.lo > 0.0 || a.hi < 0.0) { Range::new(-a.hi, -a.lo) } else { Range::ANY }),
                    Op::Unary(UnOp::BitNot, _) => Some(Range::I32),
                    Op::Unary(UnOp::ToNumeric, x) if is_num(*x) => get(*x, &r),
                    Op::Unary(op @ (UnOp::Inc | UnOp::Dec), x) if is_num(*x) => {
                        get(*x, &r).map(|a| range_bin(if *op == UnOp::Inc { BinOp::Add } else { BinOp::Sub }, a, Range::exact(1.0)))
                    }
                    _ => Some(base(i.dst)),
                };
                if let Some(val) = val {
                    let nv = match r[i.dst as usize] {
                        None => val,
                        Some(o) => Range::join(o, val),
                    };
                    if r[i.dst as usize] != Some(nv) {
                        r[i.dst as usize] = Some(nv);
                        changed = true;
                    }
                }
            }
            // block arguments → parameters (joined; widened when they keep growing)
            let mut edge = |t: u32, args: &[ValId], r: &mut Vec<Option<Range>>, changed: &mut bool| {
                // a branch's own refinement for its target holds for the values passed along the edge
                let mut act = active.clone();
                if preds[t as usize].len() == 1 {
                    apply_refs(&mut act, &refine[t as usize], r);
                }
                let get = |v: ValId, r: &Vec<Option<Range>>| {
                    let v = al(v);
                    act.get(&v).copied().or(r[v as usize])
                };
                for (k, &a) in args.iter().enumerate() {
                    let p = f.blocks[t as usize].params[k];
                    if !is_num(p) || al(p) != p {
                        continue;
                    }
                    let av = if is_num(a) { get(a, r) } else { Some(Range::ANY) };
                    let Some(av) = av else { continue };
                    let nv = match r[p as usize] {
                        None => av,
                        Some(o) => {
                            let j = Range::join(o, av);
                            if j != o {
                                grow[p as usize] += 1;
                                if head[t as usize] && grow[p as usize] > 2 { Range::widen(o, j) } else { j }
                            } else {
                                o
                            }
                        }
                    };
                    if r[p as usize] != Some(nv) {
                        r[p as usize] = Some(nv);
                        *changed = true;
                    }
                }
            };
            for (t, a) in mir::edges(b) {
                edge(t, a, &mut r, &mut changed);
            }
        }
        if !changed {
            break;
        }
        if _pass == 39 {
            // no fixpoint: give up on integers for this function (sound)
            return vec![Range::ANY; n];
        }
    }
    (0..n).map(|v| r[al(v as ValId) as usize].unwrap_or(Range::ANY)).collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// call graph SCCs (Tarjan), bottom-up order

/// The nodes on a cycle of a graph.
pub fn on_cycle(edges: &[Vec<u32>]) -> Vec<bool> {
    let mut out = vec![false; edges.len()];
    for c in sccs(edges.len(), edges) {
        if c.len() > 1 || edges[c[0] as usize].contains(&c[0]) {
            c.into_iter().for_each(|x| out[x as usize] = true);
        }
    }
    out
}

/// Strongly connected components of the call graph, callees before callers.
/// The loop nesting depth of each MIR block of `f` (predict_hot.rs).
pub fn loop_depth(f: &mir::Func) -> Vec<u32> {
    hot::loop_depth(f)
}

pub fn sccs(n: usize, edges: &[Vec<u32>]) -> Vec<Vec<u32>> {
    struct T<'e> {
        edges: &'e [Vec<u32>],
        index: Vec<u32>,
        low: Vec<u32>,
        on: Vec<bool>,
        st: Vec<u32>,
        next: u32,
        out: Vec<Vec<u32>>,
    }
    impl T<'_> {
        fn visit(&mut self, v: u32) {
            // iterative Tarjan: (node, next edge index)
            let mut work = vec![(v, 0usize)];
            self.index[v as usize] = self.next;
            self.low[v as usize] = self.next;
            self.next += 1;
            self.st.push(v);
            self.on[v as usize] = true;
            while let Some(&mut (u, ref mut ei)) = work.last_mut() {
                if *ei < self.edges[u as usize].len() {
                    let w = self.edges[u as usize][*ei];
                    *ei += 1;
                    if self.index[w as usize] == u32::MAX {
                        self.index[w as usize] = self.next;
                        self.low[w as usize] = self.next;
                        self.next += 1;
                        self.st.push(w);
                        self.on[w as usize] = true;
                        work.push((w, 0));
                    } else if self.on[w as usize] {
                        self.low[u as usize] = self.low[u as usize].min(self.index[w as usize]);
                    }
                } else {
                    work.pop();
                    if let Some(&(p, _)) = work.last() {
                        self.low[p as usize] = self.low[p as usize].min(self.low[u as usize]);
                    }
                    if self.low[u as usize] == self.index[u as usize] {
                        let mut c = Vec::new();
                        loop {
                            let w = self.st.pop().unwrap();
                            self.on[w as usize] = false;
                            c.push(w);
                            if w == u {
                                break;
                            }
                        }
                        c.sort();
                        self.out.push(c);
                    }
                }
            }
        }
    }
    let mut t = T { edges, index: vec![u32::MAX; n], low: vec![0; n], on: vec![false; n], st: Vec::new(), next: 0, out: Vec::new() };
    for v in 0..n as u32 {
        if t.index[v as usize] == u32::MAX {
            t.visit(v);
        }
    }
    t.out
}

// ---------------------------------------------------------------------------------------------------------------------
// the driver of the analyses

/// Calls made by the runtime: module initializers in evaluation order,
/// then (for --staticlib) any number of calls through the C wrappers.
pub struct Roots {
    pub inits: Vec<DeclId>,
    pub exports: Vec<(DeclId, Vec<crate::embed_sig::Ty>)>,
}

pub fn predict(funcs: &[mir::Func], roots: &Roots, opts: Opts, hints: &super::hints::Resolved) -> Predictions {
    predict_keep(funcs, roots, opts, hints).0
}

fn no_predictions(notes: Vec<String>) -> Predictions {
    Predictions { funcs: FxHashMap::default(), clones: Vec::new(), stats: Stats::default(), hint_notes: notes, calls: FxHashMap::default(), repeated: None, loop_callees: None, objproto_acc_all: true, objproto_acc_keys: FxHashSet::default(), gen_proto_intact: false, rcon_stats: rcon::BudgetStats::default() }
}

fn over_budget(g: &G, notes: Vec<String>) -> Predictions {
    if crate::prof::on() {
        eprintln!("v2: predict budget exceeded ({} instructions evaluated, budget {}): no predictions", g.work, g.budget);
    }
    no_predictions(notes)
}

/// The work budget: evaluated instructions, proportional to the program (each fact changes a bounded number of times,
/// so a solve within the k-limit stays far below it).
fn budget_of(funcs: &[mir::Func]) -> (u64, u64) {
    let size: u64 = funcs.iter().map(|f| f.blocks.iter().map(|b| b.insts.len() as u64 + 1).sum::<u64>()).sum();
    (size, BUDGET_PER_INST * size + 100_000)
}

/// `NK::Env(f, RET_ESC)` not empty: what function f returns escapes (a bound function of it went to unknown code)
const RET_ESC: u32 = u32::MAX;

/// Own keys of function objects and of Function.prototype (a method call of another key on a function object finds the
/// function's own property or Object.prototype's)
const FN_PROTO_KEYS: [&str; 9] = ["call", "apply", "bind", "toString", "constructor", "length", "name", "arguments", "caller"];

/// Does `op` make a site (an abstract object of the shape flow)? `FuncObj` aside (one site per function, `fobj_site`).
pub fn makes_site(op: &Op) -> bool {
    matches!(op, Op::NewObj(..) | Op::NewArr(_) | Op::CallMethod(..) | Op::Call(..) | Op::MakeClosure(..) | Op::NewCell(_))
        || matches!(op, Op::Native(n, _) if n == "__tsn2_js_species_create")
        || matches!(op, Op::Construct(_, _, _, text) if text == "Array")
        || matches!(op, Op::Prim(Prim::GetIterator, _))
}

/// The site `op` makes (None: none, or a closure of a function the program does not have).
fn site_kind(op: &Op, fidx: &FxHashMap<DeclId, u32>) -> Option<SiteKind> {
    match op {
        Op::NewObj(keys, _) => {
            let mut dk: Vec<String> = Vec::new();
            for k in keys {
                if !dk.contains(k) {
                    dk.push(k.clone());
                }
            }
            // the runtime's literal class: inline capacity = number of keys written (4 for {}); > 32: built key by key
            let shape = (!keys.is_empty() && keys.len() <= 32).then(|| Shape { cap: keys.len() as u32, keys: dk.clone() });
            Some(SiteKind::Obj(shape, dk))
        }
        Op::CallMethod(_, k, _, _) if k == "bind" => Some(SiteKind::Bound),
        Op::CallMethod(_, k, _, _) if k == "create" => Some(SiteKind::Obj(None, Vec::new())),
        Op::NewArr(_) | Op::CallMethod(..) | Op::Call(..) => Some(SiteKind::Arr),
        Op::Native(n, _) if n == "__tsn2_js_species_create" => Some(SiteKind::Arr),
        // `new Array(...)` (by its source text: class.rs `new_array` checks the callee is the built-in)
        Op::Construct(_, _, _, text) if text == "Array" => Some(SiteKind::Arr),
        Op::Prim(Prim::GetIterator, _) => Some(SiteKind::ArrIter),
        Op::MakeClosure(d, _) => fidx.get(d).map(|&t| SiteKind::Closure(t)),
        Op::NewCell(_) => Some(SiteKind::Cell),
        _ => None,
    }
}

/// `predict`, and the solved state for `predict_again` (None when the budget ran out).
pub fn predict_keep(funcs: &[mir::Func], roots: &Roots, opts: Opts, hints: &super::hints::Resolved) -> (Predictions, Option<Frozen>) {
    if !opts.any() {
        return (no_predictions(Vec::new()), None);
    }
    let g = match solve_program(funcs, roots, opts, None) {
        Ok(g) => g,
        Err(g) => return (over_budget(&g, hints.ignored.clone()), None),
    };
    let (g, mut p) = hinted_finish(g, opts, hints);
    p.calls = calls::init_calls(&g, &roots.inits);
    let strict = std::env::var("TSN_V2_HOT").is_ok_and(|v| v == "strict");
    if !strict
        && let Some(sc) = g.ctr_scan.get()
    {
        p.repeated = Some(sc.hot.clone());
        p.loop_callees = Some(sc.lc.clone());
    } else {
        p.repeated = Some(hot::repeated(&g, strict));
        p.loop_callees = Some(hot::loop_callees(&g));
    }
    (p, Some(inc::freeze(g)))
}

/// The whole-program solve. `assumed`: the module variables known initialized (None: found by `initialized_mod_vars`).
/// Err: the work budget ran out (the facts are incomplete).
fn solve_program<'a>(funcs: &'a [mir::Func], roots: &Roots, opts: Opts, assumed: Option<FxHashSet<DeclId>>) -> Result<G<'a>, G<'a>> {
    let inits = &roots.inits;
    let (size, budget) = budget_of(funcs);
    let mut fidx = FxHashMap::default();
    for (i, f) in funcs.iter().enumerate() {
        fidx.insert(f.id, i as u32);
    }
    // sites, in function order then value order (deterministic)
    let mut sites = Vec::new();
    let mut site_at = FxHashMap::default();
    let mut fobj_site = FxHashMap::default();
    let mut lit_sites = Vec::new();
    let mut tup_len = FxHashMap::default();
    for (fi, f) in funcs.iter().enumerate() {
        for b in &f.blocks {
            for i in &b.insts {
                if let Some(k) = site_kind(&i.op, &fidx) {
                    // (no predictions are used in a generator or an async function: its literals are ordinary arrays)
                    if let Op::NewArr(xs) = &i.op {
                        if !is_gen(f) {
                            lit_sites.push(sites.len());
                        }
                        if xs.len() <= 4 {
                            tup_len.insert(sites.len() as u32, xs.len() as u8);
                        }
                    }
                    site_at.insert((fi as u32, i.dst), sites.len() as u32);
                    sites.push(k);
                }
                if let Op::FuncObj(d) = &i.op {
                    if let Some(&t) = fidx.get(d) {
                        fobj_site.entry(t).or_insert_with(|| {
                            sites.push(SiteKind::Closure(t));
                            sites.len() as u32 - 1
                        });
                    }
                }
            }
        }
    }
    let mut cls = class::sites(funcs, &fidx, &mut sites, &mut site_at);
    if opts.fctor {
        class::fctor_sites(funcs, &fidx, &mut sites, &mut cls);
    }
    ta::find(funcs, &mut sites, &mut cls);
    bctor::find(funcs, &mut sites, &mut site_at);
    let ns = sites.len();
    let nf = funcs.len();
    let mut lit_arr = vec![false; ns];
    for s in lit_sites {
        lit_arr[s] = true;
    }
    let lib = lib::lib_table(funcs, &fidx, &site_at);
    let (fresh_cjs_gets, fresh_cjs_loads) = fresh_cjs_gets_of(funcs, &fidx, &site_at);
    let rets = ro::ret_params(funcs);
    let ret_k = ro::ret_consts(funcs, &rets);
    let mut g = G {
        opts,
        funcs,
        fidx: fidx.clone(),
        sites,
        site_at,
        fobj_site,
        keys: Vec::new(),
        key_ix: FxHashMap::default(),
        nodes: Vec::new(),
        node_keys: Vec::new(),
        nid: FxHashMap::default(),
        readers: Vec::new(),
        site_nodes: vec![Vec::new(); ns],
        vals: funcs.iter().map(|f| vec![AV::default(); f.tys.len()]).collect(),
        def_loc: funcs.par_iter().map(build_def_loc).collect(),
        rpos: vec![None; nf],
        inh_idx: std::sync::OnceLock::new(),
        unread: unread_values(funcs),
        args_local: funcs.par_iter().map(args_local_info).collect(),
        fresh_cjs_gets,
        fresh_cjs_loads,
        cond_wraps: funcs.par_iter().map(cond_wrap_of).collect(),
        cond_wrap_sites: FxHashMap::default(),
        fproto_shared: FxHashSet::default(),
        tonly: Vec::new(),
        in_getelem: false,
        copied_to: FxHashMap::default(),
        esc: vec![false; ns],
        fn_esc: vec![false; nf],
        unsealed: vec![false; ns],
        seal_keys: if opts.seal { seal::keys() } else { seal::Keys { proto: FxHashSet::default(), all: FxHashSet::default(), acc: FxHashSet::default() } },
        ro: Vec::new(),
        ro_alias: Vec::new(),
        num_keys: (0, Vec::new()),
        rets,
        ret_k,
        prog_strs: inh::prog_strs(funcs),
        ek_gen: FxHashSet::default(),
        leak: vec![false; ns],
        integ: FxHashSet::default(),
        untracked_integ: None,
        ro_div: FxHashMap::default(),
        queue: Vec::new(),
        queued: vec![false; nf],
        cur: 0,
        initialized: FxHashSet::default(),
        escape_stack: Vec::new(),
        def_known: false,
        sym_key: None,
        proto_uses: FxHashMap::default(),
        proto_depth: 0,
        cur_g: false,
        cur_gobjs: Vec::new(),
        cur_gw_rt: false,
        param_strs: FxHashMap::default(),
        dry: None,
        lit_arr,
        tup_len,
        tup_dirty: FxHashSet::default(),
        lib,
        cur_dst: 0,
        brefs: vec![None; nf],
        used: vec![None; nf],
        cur_blk: 0,
        reader_set: FxHashSet::default(),
        work: 0,
        budget,
        cls,
        grew: 0,
        ctr_scan: std::sync::OnceLock::new(),
        num_fields: std::sync::OnceLock::new(),
        assumed: FxHashMap::default(),
    };
    // the entry points the driver calls (module inits, CommonJS modules' ES-module wrappers: src/compile.rs `inits`), with
    // `this` undefined — the solve sees no call of them (predict_reach.rs `never_called`)
    for d in inits {
        if let Some(&fi) = g.fidx.get(d) {
            g.flow(NK::This(fi), &AV::prim(P_UNDEF));
        }
    }
    g.seal_init();
    (g.ro, g.ro_alias, g.tonly) = ro::ro_program_full(funcs, &fidx, &g.rets, opts);
    // A host call is one more caller. Use the full ABI argument list even
    // when `arguments` lowered the function to a single rest parameter.
    for (id, params) in &roots.exports {
        use crate::embed_sig::Ty;
        let args: Vec<_> = params.iter().map(|&ty| match ty {
            Ty::Number => AV::num(Range::ANY),
            Ty::Boolean => AV::prim(P_BOOL),
            Ty::String => AV::prim(P_STR),
            Ty::Handle => AV::num(Range::U32),
            Ty::Void => unreachable!(),
            Ty::U8 | Ty::U8Clamped | Ty::I8 | Ty::U16 | Ty::I16 | Ty::U32 | Ty::I32 | Ty::F32 | Ty::F64 => ta::embed_view(&g, ty),
        }).collect();
        g.enter_fn(fidx[id], &args, &AV::prim(P_UNDEF));
    }
    if let Some(a) = assumed {
        g.initialized = a;
        let mut ok = g.solve();
        while ok {
            let bad = class::bad_fields(&g);
            if bad.is_empty() {
                break;
            }
            for (fk, fs) in bad {
                g.cls.bad_fields.insert(fk);
                fs.into_iter().for_each(|f| g.enqueue(f));
            }
            ok = g.run();
        }
        return if ok { Ok(g) } else { Err(g) };
    }
    // Loads that cannot run before the variable's store (`initialized_mod_vars`) do not see the initial undefined. Which
    // loads those are depends on the call graph, which depends on the solve: assume-guarantee. Assume every variable that
    // passes the check without calls, solve, re-check against the solved call graph; a variable that fails is dropped
    // (its loads see undefined: the facts only grow, the solve continues from where it is) until the check holds for every
    // assumed variable. Sound: in a run, take the first load of an assumed variable before its store; everything before it
    // ran as the facts say (they are a fixpoint under the assumption, which held so far), so its calls are edges of the
    // solved call graph, and the check would have dropped the variable.
    let mut loaders: FxHashMap<DeclId, Vec<u32>> = FxHashMap::default();
    for (fi, f) in funcs.iter().enumerate() {
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            if let Op::LoadModVar(d) = i.op {
                let l = loaders.entry(d).or_default();
                if l.last() != Some(&(fi as u32)) {
                    l.push(fi as u32);
                }
            }
        }
    }
    g.initialized = initialized_mod_vars(funcs, &fidx, inits, &vec![Vec::new(); nf + 1], None, None);
    let mut queued_all = false;
    let mut rounds = 0;
    loop {
        let ok = if queued_all { g.run() } else { g.solve() };
        queued_all = true;
        if !ok {
            return Err(g);
        }
        rounds += 1;
        // field checks the program's own code breaks (predict_class.rs bad_fields): dropped, the solve goes on
        let bad = class::bad_fields(&g);
        if !bad.is_empty() {
            for (fk, fs) in bad {
                g.cls.bad_fields.insert(fk);
                fs.into_iter().for_each(|f| g.enqueue(f));
            }
            continue;
        }
        let ce = callee_edges(&g);
        let holds = initialized_mod_vars(funcs, &fidx, inits, &ce, Some(&g), Some(&g.initialized));
        let mut dropped: Vec<DeclId> = g.initialized.iter().filter(|d| !holds.contains(d)).copied().collect();
        if dropped.is_empty() {
            break;
        }
        dropped.sort();
        for d in &dropped {
            g.initialized.remove(d);
            for &l in loaders.get(d).map(|v| v.as_slice()).unwrap_or(&[]) {
                g.enqueue(l);
            }
        }
    }
    if crate::prof::on() {
        eprintln!(
            "[prof-v2] predict: {} instructions evaluated, {size} MIR instructions, {} functions, budget {}; {} rounds, {} module variables initialized",
            g.work,
            funcs.len(),
            g.budget,
            rounds,
            g.initialized.len()
        );
    }
    Ok(g)
}

/// AGO hints (a dry run of each hinted function with the hinted parameter kinds gives its clone's values), then the
/// predictions.
fn hinted_finish<'a>(g: G<'a>, opts: Opts, hints: &super::hints::Resolved) -> (G<'a>, Predictions) {
    hinted_finish_inner(g, opts, hints, true)
}

fn hinted_finish_drop(g: G<'_>, opts: Opts, hints: &super::hints::Resolved) -> Predictions {
    hinted_finish_inner(g, opts, hints, false).1
}

fn hinted_finish_inner<'a>(mut g: G<'a>, opts: Opts, hints: &super::hints::Resolved, keep_g: bool) -> (G<'a>, Predictions) {
    let funcs = g.funcs;
    let mut dry_runs: Vec<(u32, Vec<u8>, Vec<AV>, bool)> = Vec::new();
    let mut notes: Vec<String> = hints.ignored.clone();
    if opts.hints {
        for (d, kinds) in &hints.by_func {
            let Some(&fi) = g.fidx.get(d) else { continue };
            let name = &funcs[fi as usize].name;
            if funcs[fi as usize].rest || is_gen(&funcs[fi as usize]) {
                notes.push(format!("{name}: rest parameter / generator / async function: hint ignored"));
                continue;
            }
            let mut ps = Vec::new();
            let mut useful = false;
            let mut kinds2 = kinds.clone();
            for (i, &k) in kinds.iter().enumerate() {
                let n = g.nid.get(&NK::Param(fi, i as u32)).copied();
                let orig = n.map(|n| g.nodes[n as usize].clone()).unwrap_or_default();
                if k == 0 {
                    ps.push(orig);
                    continue;
                }
                let narrowed = if orig.top { AV::prim(k) } else { AV { prim: orig.prim & k, num: orig.num, ..AV::default() } };
                if narrowed.prim == 0 {
                    notes.push(format!("{name}: parameter {i}: the hint contradicts the analysis (never one of the hinted kinds): ignored"));
                    kinds2[i] = 0;
                    ps.push(orig);
                } else if narrowed == orig {
                    notes.push(format!("{name}: parameter {i}: already proven: hint not needed"));
                    kinds2[i] = 0;
                    ps.push(orig);
                } else {
                    useful = true;
                    ps.push(narrowed);
                }
            }
            if !useful {
                continue;
            }
            g.dry = Some((fi, ps));
            let saved = std::mem::replace(&mut g.vals[fi as usize], vec![AV::default(); funcs[fi as usize].tys.len()]);
            g.eval(fi);
            let vals = std::mem::replace(&mut g.vals[fi as usize], saved);
            g.dry = None;
            notes.push(format!("{name}: specialized for {kinds2:?}"));
            dry_runs.push((fi, kinds2, vals, false));
        }
    }
    // declared / inferred parameter kinds (predict_pspec.rs): the same clones, for functions without a hint
    if opts.calls {
        let hinted: FxHashSet<DeclId> = dry_runs.iter().map(|d| funcs[d.0 as usize].id).collect();
        for (fi, kinds) in pspec::kinds(&g, &hints.declared, &|d| hinted.contains(&d) || hints.lib.contains(&d)) {
            let mut ps = Vec::new();
            let mut kinds2 = kinds.clone();
            for (i, &k) in kinds.iter().enumerate() {
                let n = g.nid.get(&NK::Param(fi, i as u32)).copied();
                let orig = n.map(|n| g.nodes[n as usize].clone()).unwrap_or_default();
                match (k != 0).then(|| pspec::narrow(&orig, k)).flatten() {
                    Some(a) => ps.push(a),
                    None => {
                        kinds2[i] = 0;
                        ps.push(orig);
                    }
                }
            }
            if std::env::var("TSN_V2_PSPEC_WHY").is_ok_and(|v| v == "1") {
                eprintln!("pspec clone {}: {:?} → {:?}", funcs[fi as usize].name, kinds, kinds2);
            }
            if kinds2.iter().all(|&k| k == 0) {
                continue;
            }
            g.dry = Some((fi, ps));
            let saved = std::mem::replace(&mut g.vals[fi as usize], vec![AV::default(); funcs[fi as usize].tys.len()]);
            g.eval(fi);
            let vals = std::mem::replace(&mut g.vals[fi as usize], saved);
            g.dry = None;
            dry_runs.push((fi, kinds2, vals, true));
        }
    }
    if !keep_g {
        g.shrink_for_finish();
    }
    let mut p = finish(&g, opts, &dry_runs);
    // receiver-contract clones (predict_rcon.rs; not of lib's functions)
    p.rcon_stats = rcon::clones(&g, &mut p.funcs, &mut p.clones, &hints.lib);
    p.stats.hints_ignored = notes.iter().filter(|n| !n.contains("specialized for")).count();
    p.hint_notes = notes;
    (g, p)
}

/// Module variables none of whose loads can run before their store: stored by one module init before any code can run there,
/// and not loaded by a function that an earlier module init may call; or stored by the end of an init, and loaded only by functions
/// that the code run so far does not name (those of modules that run later). Within the init itself, loads after the store.
/// `callees`: call graph edges per function (`callee_edges`; index = number of functions: unknown code).
fn initialized_mod_vars(funcs: &[mir::Func], fidx: &FxHashMap<DeclId, u32>, inits: &[DeclId], callees: &[Vec<u32>], solved: Option<&G>, filter: Option<&FxHashSet<DeclId>>) -> FxHashSet<DeclId> {
    let mut out = FxHashSet::default();
    let makers = modvar::sole_makers(funcs, fidx);
    let mut seen = vec![false; funcs.len() + 1];
    let first = modvar::first_named(funcs, fidx, inits);
    let init_set: FxHashSet<u32> = inits.iter().filter_map(|id| fidx.get(id).copied()).collect();
    // variables stored per init function, and loader functions per variable
    let mut stored_by: FxHashMap<u32, FxHashSet<DeclId>> = FxHashMap::default();
    let mut loaders: FxHashMap<DeclId, FxHashSet<u32>> = FxHashMap::default();
    let mut in_eval_mods: FxHashSet<DeclId> = FxHashSet::default();
    for (fi, f) in funcs.iter().enumerate() {
        let fi = fi as u32;
        let is_init = init_set.contains(&fi);
        for b in &f.blocks {
            for i in &b.insts {
                match &i.op {
                    Op::StoreModVar(d, _) => {
                        if is_init && filter.is_none_or(|flt| flt.contains(d)) {
                            stored_by.entry(fi).or_default().insert(*d);
                        }
                    }
                    Op::LoadModVar(d) => {
                        if filter.is_none_or(|flt| flt.contains(d)) {
                            loaders.entry(*d).or_default().insert(fi);
                        }
                    }
                    Op::EvalMods(steps) => {
                        for s in steps {
                            if is_init && filter.is_none_or(|flt| flt.contains(&s.flag)) {
                                stored_by.entry(fi).or_default().insert(s.flag);
                            }
                            if filter.is_none_or(|flt| flt.contains(&s.flag)) {
                                loaders.entry(s.flag).or_default().insert(fi);
                            }
                            in_eval_mods.insert(s.func);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let mut rctx = solved.map(|_| modvar::ReachCtx::new(funcs, callees.len()));
    for (k, id) in inits.iter().enumerate() {
        let Some(&ii) = fidx.get(id) else { continue };
        if let Some(mine) = stored_by.get(&ii) {
            let f = &funcs[ii as usize];
            let (early, at_entry) = early_stores(f);
            let at_return = modvar::stored_at_return(f, &at_entry);
            let static_only = !in_eval_mods.contains(id);
            let mut init_callees: Option<modvar::InitInstCallees> = None;
            for &d in mine {
                let mut computed_rb = false;
                let ok = loaders.get(&d).is_none_or(|ls| {
                    ls.iter().all(|&l| {
                        if l == ii {
                            // loads in the init itself: after the store on every path
                            load_after_store(&funcs[l as usize], &at_entry, d)
                        } else if (early.contains(&d) || makers.get(&l) == Some(&ii) && modvar::made_after_store(f, &at_entry, d, funcs[l as usize].id)) && !(seen[l as usize] && first[l as usize] < k as u32)
                            || at_return.contains(&d) && first[l as usize] > k as u32
                        {
                            true
                        } else if at_return.contains(&d) && static_only && !(seen[l as usize] && first[l as usize] < k as u32) {
                            match solved {
                                None => true, // optimistic round 0 (re-checked against solved call graph)
                                Some(g) => {
                                    let ctx = rctx.as_mut().unwrap();
                                    if !computed_rb {
                                        let ic = init_callees.get_or_insert_with(|| ctx.build_init_callees(g, ii, &at_entry));
                                        ctx.compute_before_store(f, &at_entry, ic, d, callees);
                                        computed_rb = true;
                                    }
                                    !ctx.is_reached(l, callees)
                                }
                            }
                        } else {
                            false
                        }
                    })
                });
                if ok {
                    out.insert(d);
                }
            }
        }
        // the functions this init may reach run before the next init
        modvar::reach(&mut seen, callees, ii);
    }
    out
}

/// Functions that can never throw given the predictions (fixpoint over direct calls): no `throw`, and every instruction with
/// an exception edge is one of: arithmetic / comparison of two proven numbers, a numeric unary operation of a proven number,
/// a proven slot / scalar-replaced field / array length access, a direct call (CallDirect, or a [[Call]] predicted Direct)
/// of such a function. Generators, async functions and module inits are never in the set.
fn pred_nothrow(g: &G, funcs: &FxHashMap<DeclId, FuncPred>) -> FxHashSet<DeclId> {
    let num = |p: &FuncPred, v: ValId| matches!(p.reps[v as usize], Rep::F64 | Rep::I32 | Rep::I64);
    let mut cand: FxHashSet<DeclId> = g
        .funcs
        .iter()
        .filter(|f| !f.is_init && !is_gen(f) && funcs.contains_key(&f.id) && !f.blocks.iter().any(|b| matches!(b.term, Term::Throw(..))))
        .map(|f| f.id)
        .collect();
    loop {
        let before = cand.len();
        for f in g.funcs.iter() {
            if !cand.contains(&f.id) {
                continue;
            }
            let p = &funcs[&f.id];
            let ok = f.blocks.iter().all(|b| {
                b.insts.iter().all(|i| {
                    if matches!(i.exc, mir::Exc::None) {
                        return true;
                    }
                    match (&i.op, p.insts.get(&i.dst)) {
                        (Op::Bin(op, a, b), _) => !matches!(op, BinOp::In | BinOp::InstanceOf) && num(p, *a) && num(p, *b),
                        (Op::Unary(op, a), _) => !matches!(op, UnOp::Typeof) && num(p, *a),
                        (Op::TypeChk(_, c), Some(IPred::TyProven | IPred::TyPass)) => !c.mode.debug(),
                        (Op::GetProp(..) | Op::SetProp(..), Some(IPred::Slot(..) | IPred::SrField(_))) => true,
                        (Op::GetProp(_, k), Some(IPred::Arr | IPred::TaLen)) => k == "length",
                        (Op::CallDirect(d, _), _) | (Op::Call(..), Some(IPred::Direct(d))) => cand.contains(d),
                        _ => false,
                    }
                })
            });
            if !ok {
                cand.remove(&f.id);
            }
        }
        if cand.len() == before {
            return cand;
        }
    }
}

fn load_after_store(f: &mir::Func, at_entry: &[Option<FxHashSet<DeclId>>], d: DeclId) -> bool {
    for (bi, b) in f.blocks.iter().enumerate() {
        let Some(s) = &at_entry[bi] else { continue }; // unreachable block
        let mut stored = s.contains(&d);
        for i in &b.insts {
            match i.op {
                Op::StoreModVar(x, _) if x == d => stored = true,
                Op::LoadModVar(x) if x == d && !stored => return false,
                _ => {}
            }
        }
    }
    true
}

/// Call graph edges from the solved callee sets (direct calls, closures called by value or as methods, callbacks of natives,
/// and every function whose object reached a call of a value).
/// A call of unknown code is one edge to a virtual node (index = number of functions) whose edges are every escaped
/// function: the same reachability, without a per-call list of every escaped function.
fn callee_edges(g: &G) -> Vec<Vec<u32>> {
    let nf = g.funcs.len();
    let mut e: Vec<Vec<u32>> = vec![Vec::new(); nf + 1];
    e[nf] = g.fn_esc.iter().enumerate().filter(|x| *x.1).map(|x| x.0 as u32).collect();
    let mut seen: FxHashSet<(u32, u32)> = FxHashSet::default();
    for (fi, f) in g.funcs.iter().enumerate() {
        let mut add = |t: u32| {
            if seen.insert((fi as u32, t)) {
                e[fi].push(t);
            }
        };
        for b in &f.blocks {
            for i in &b.insts {
                let vals = &g.vals[fi];
                let funcs_of = |v: &AV| -> Vec<u32> {
                    v.objs.iter().filter_map(|&s| if let SiteKind::Closure(t) = g.sites[s as usize] { Some(t) } else { None }).collect()
                };
                match &i.op {
                    Op::CallDirect(d, _) => {
                        if let Some(&t) = g.fidx.get(d) {
                            add(t);
                        }
                    }
                    Op::EvalMods(steps) => {
                        for s in steps {
                            if let Some(&t) = g.fidx.get(&s.func) {
                                add(t);
                            }
                        }
                    }
                    Op::Call(fv, _, args) => {
                        for t in funcs_of(&vals[*fv as usize]) {
                            add(t);
                        }
                        for a in args {
                            for t in funcs_of(&vals[*a as usize]) {
                                add(t);
                            }
                        }
                        if vals[*fv as usize].top {
                            add(nf as u32);
                        }
                    }
                    Op::CallMethod(o, k, args, _) => {
                        // own methods of the receiver's sites, prototype methods, and callbacks handed to natives
                        for &s in &vals[*o as usize].objs {
                            if let Some(&ki) = g.key_ix.get(k.as_str()) {
                                if let Some(&n) = g.nid.get(&NK::Field(s, ki)) {
                                    for t in funcs_of(&g.nodes[n as usize]) {
                                        add(t);
                                    }
                                }
                            }
                            if let Some(&n) = g.nid.get(&NK::Dyn(s)) {
                                for t in funcs_of(&g.nodes[n as usize]) {
                                    add(t);
                                }
                            }
                        }
                        if let Some(mc) = class::method_cands(g, &vals[*o as usize], k) {
                            for t in funcs_of(&mc) {
                                add(t);
                            }
                        }
                        for a in args {
                            for t in funcs_of(&vals[*a as usize]) {
                                add(t);
                            }
                        }
                        if vals[*o as usize].top {
                            add(nf as u32);
                        }
                    }
                    Op::CallMethodElem(..) => {
                        // receiver escaped: every escaped closure (added below)
                    }
                    Op::Construct(fv, args, _, _) => {
                        for a in args {
                            for t in funcs_of(&vals[*a as usize]) {
                                add(t);
                            }
                        }
                        for t in funcs_of(&vals[*fv as usize]) {
                            add(t);
                        }
                        for &s in &vals[*fv as usize].objs {
                            if let Some(&(ct, _)) = g.cls.class.get(&s) {
                                add(ct);
                            } else if let Some(&(ct, _, _)) = g.cls.fctor.get(&s) {
                                add(ct);
                            }
                        }
                        if vals[*fv as usize].top {
                            add(nf as u32);
                        }
                    }
                    _ => {}
                }
                if may_run_code(&i.op) && (matches!(i.op, Op::CallMethodElem(..)) || vals[i.dst as usize].top) {
                    add(nf as u32);
                }
            }
        }
    }
    for x in &mut e {
        x.sort();
    }
    e
}

fn rep_of(f: &mir::Func, v: ValId, av: &AV, r: Range, opts: Opts) -> Rep {
    match f.tys[v as usize] {
        MTy::Cell => Rep::Cell,
        MTy::Bool => Rep::Bool,
        MTy::F64 => num_rep(r, opts),
        MTy::V if opts.unbox && av.only_num() => num_rep(r, opts),
        MTy::V if opts.unbox && av.only_bool() => Rep::Bool,
        MTy::V => Rep::V,
    }
}
/// Integer representations only where they save work. A number loaded from a heap slot (a property, an element, a cell) is
/// a boxed double: unboxing it as a double is free, as an integer it is a conversion. Integer arithmetic on a double
/// operand converts it too, and its result usually goes back into a double (a store, a call argument). So loads are F64,
/// and `+ - *`, increments and block parameters are integers only when every number operand is (a fixpoint: demotion
/// only). `%`, bit operations and comparisons keep their reps (an integer `%` beats fmod even after a conversion).
fn int_where_it_pays(f: &mir::Func, reps: &mut [Rep]) {
    let is_int = |r: Rep| matches!(r, Rep::I32 | Rep::I64);
    for b in &f.blocks {
        for i in &b.insts {
            // (`length` is not a slot: an array's length is an integer in the runtime)
            let load = match &i.op {
                Op::GetProp(_, k) => k != "length",
                Op::GetElem(..) | Op::LoadCell(..) => true,
                _ => false,
            };
            if load && is_int(reps[i.dst as usize]) {
                reps[i.dst as usize] = Rep::F64;
            }
        }
    }
    let num = |r: Rep| matches!(r, Rep::I32 | Rep::I64 | Rep::F64);
    loop {
        let mut changed = false;
        for b in &f.blocks {
            for i in &b.insts {
                if !is_int(reps[i.dst as usize]) {
                    continue;
                }
                let ops: Vec<ValId> = match &i.op {
                    Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, x, y) => vec![*x, *y],
                    // A declared number field may have a check between its load
                    // and arithmetic. Keep the check and its range fact, but
                    // don't convert its double back to an integer here.
                    Op::TypeChk(x, c) if c.kind == super::types::Kind::Field && !c.mode.debug() => vec![*x],
                    Op::Unary(UnOp::Inc | UnOp::Dec | UnOp::Neg | UnOp::Plus | UnOp::ToNumeric, x) | Op::ToNum(x) => vec![*x],
                    _ => continue,
                };
                if ops.iter().any(|&x| reps[x as usize] == Rep::F64) {
                    reps[i.dst as usize] = Rep::F64;
                    changed = true;
                }
            }
            for (t, args) in mir::edges(b) {
                for (k, &a) in args.iter().enumerate() {
                    let p = f.blocks[t as usize].params[k];
                    if is_int(reps[p as usize]) && num(reps[a as usize]) && !is_int(reps[a as usize]) {
                        reps[p as usize] = Rep::F64;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}
fn num_rep(r: Range, opts: Opts) -> Rep {
    if !opts.int {
        Rep::F64
    } else if r.is_i32() {
        Rep::I32
    } else if r.is_i53() {
        Rep::I64
    } else {
        Rep::F64
    }
}
/// signature reps: parameters and results cross the [[Call]] entry; ints there are I32 only
fn sig_rep(av: &AV, opts: Opts) -> Rep {
    if !opts.calls || !opts.unbox {
        Rep::V
    } else if av.only_num() {
        if opts.int && av.num.is_i32() { Rep::I32 } else { Rep::F64 }
    } else if av.only_bool() {
        Rep::Bool
    } else {
        Rep::V
    }
}

fn finish(g: &G, opts: Opts, dry_runs: &[(u32, Vec<u8>, Vec<AV>, bool)]) -> Predictions {
    let mut stats = Stats { sites: g.sites.len(), escaped: g.esc.iter().filter(|&&e| e).count(), ..Stats::default() };
    stats.sealed = (0..g.sites.len()).filter(|&s| matches!(g.sites[s], SiteKind::Obj(Some(_), _)) && !g.unsealed[s]).count();
    let node_av = |k: NK| g.nid.get(&k).map(|&n| g.nodes[n as usize].clone()).unwrap_or_default();
    let eval_funcs: FxHashSet<DeclId> = g.funcs.iter().flat_map(|f| f.blocks.iter()).flat_map(|b| b.insts.iter()).flat_map(|i| match &i.op {
        Op::EvalMods(steps) => steps.iter().map(|s| s.func).collect::<Vec<_>>(),
        _ => Vec::new(),
    }).collect();
    let sigs: Vec<Sig> = (0..g.funcs.len() as u32)
        .map(|fi| {
            let f = &g.funcs[fi as usize];
            if f.is_init || is_gen(f) || eval_funcs.contains(&f.id) {
                return Sig::generic(f.nparams);
            }
            let params = (0..f.nparams).map(|i| sig_rep(&node_av(NK::Param(fi, i)), opts)).collect();
            Sig { params, ret: sig_rep(&node_av(NK::Ret(fi)), opts) }
        })
        .collect();
    for s in &sigs {
        stats.unboxed_params += s.params.iter().filter(|&&r| r != Rep::V).count();
    }
    let names = names::by_name(g, &sigs, opts);
    let mut co = names::co_named(g, opts);
    match names::conames_scope() {
        1 => {
            let lc = hot::loop_callees(g);
            co.retain(|(fi, _), _| lc.contains(&g.funcs[*fi as usize].id));
        }
        2 => {
            let rep = hot::repeated(g, false);
            co.retain(|(fi, _), _| rep.contains(&g.funcs[*fi as usize].id));
        }
        _ => {}
    }
    let clean_prototypes = opts.alloc && opts.proofs && clean_index_prototypes(g);
    let func_pred = |fi: u32, avs: &[AV], sig: Sig, generic: bool| func_pred(g, fi, avs, sig, &sigs, &names, &co, opts, generic, clean_prototypes);
    contract::prewarm(g);
    // (a contract whose failed check runs the generic body: that body's predictions too, `FuncPred::ctr_generic`, predict_rcon.rs)
    let two = contract::mode() == 1 && contract::on_fail_generic();
    let per: Vec<(FuncPred, Stats)> = (0..g.funcs.len())
        .into_par_iter()
        .map(|fi| {
            let (mut p, s) = func_pred(fi as u32, &g.vals[fi], sigs[fi].clone(), false);
            if two && p.contract.as_ref().is_some_and(|c| c.apply && (!c.keys.is_empty() || !c.methods.is_empty())) {
                p.ctr_generic = Some(Box::new(func_pred(fi as u32, &g.vals[fi], sigs[fi].clone(), true).0));
            }
            (p, s)
        })
        .collect();
    let mut funcs = FxHashMap::default();
    for (fi, (p, s)) in per.into_iter().enumerate() {
        stats.slot += s.slot;
        stats.guard += s.guard;
        stats.generic_prop += s.generic_prop;
        stats.direct += s.direct;
        stats.sr += s.sr;
        stats.i32 += s.i32;
        stats.i64 += s.i64;
        stats.f64 += s.f64;
        // generators / async functions run as resumable machines (emit_c_exc.rs): generic code, no predictions, except
        // what other functions decided and this one must agree with: the module variables' representations (the
        // globals' C types) and the direct-entry signatures of its callees
        if !is_gen(&g.funcs[fi]) || opts.genopt {
            let mut p = p;
            p.check = opts.check;
            if opts.proofs {
                // a complete solve only: an exhausted budget never gets here (`over_budget` gives no predictions: Top everywhere,
                // never the empty fact a trap would be read from)
                assert!(g.work <= g.budget, "v2: unreachable code from an incomplete solve");
                if reach::never_called(g, fi as u32) {
                    p.dead_fn = true;
                } else {
                    (p.traps, p.dead_blocks) = reach::unreached(&g.funcs[fi], &g.vals[fi]);
                }
            }
            funcs.insert(g.funcs[fi].id, p);
        } else {
            let insts = p.insts.into_iter().filter(|x| matches!(x.1, IPred::TyProven | IPred::TyPass)).collect();
            let dead_fn = opts.proofs && reach::never_called(g, fi as u32);
            funcs.insert(g.funcs[fi].id, FuncPred { insts, mods: p.mods, sigs: p.sigs, inst_cap: p.inst_cap, dead_fn, check: dead_fn && opts.check, ..FuncPred::none(&g.funcs[fi]) });
        }
    }
    // the throws summary under the predictions: functions none of whose instructions can throw given what is proven
    if opts.calls {
        let nt = pred_nothrow(g, &funcs);
        for f in g.funcs.iter() {
            let Some(p) = funcs.get(&f.id) else { continue };
            let mut set = std::collections::BTreeSet::new();
            for b in &f.blocks {
                for i in &b.insts {
                    let d = match (&i.op, p.insts.get(&i.dst)) {
                        (Op::CallDirect(d, _), _) | (Op::Call(..), Some(IPred::Direct(d))) => *d,
                        _ => continue,
                    };
                    if nt.contains(&d) {
                        set.insert(d);
                    }
                }
            }
            if let Some(p) = funcs.get_mut(&f.id) {
                p.nothrow_calls = set;
            }
        }
    }
    // module variables only a (non-resumable) module init touches: locals of the init
    if opts.unbox && opts.modlocal {
        let mut users: BTreeMap<DeclId, Option<u32>> = BTreeMap::new(); // None: more than one function
        for (fi, f) in g.funcs.iter().enumerate() {
            for b in &f.blocks {
                for i in &b.insts {
                    if let Op::LoadModVar(d) | Op::StoreModVar(d, _) = i.op {
                        let e = users.entry(d).or_insert(Some(fi as u32));
                        if *e != Some(fi as u32) {
                            *e = None;
                        }
                    } else if let Op::EvalMods(steps) = &i.op {
                        for s in steps {
                            users.insert(s.flag, None);
                        }
                    }
                }
            }
        }
        let mut at_entry: BTreeMap<u32, Vec<Option<FxHashSet<DeclId>>>> = BTreeMap::new();
        for (d, u) in users {
            let Some(fi) = u else { continue };
            let f = &g.funcs[fi as usize];
            if !f.is_init || is_gen(f) {
                continue;
            }
            // an init may be entered more than once (its evaluated-guard): only a variable it stores before every load
            // (on every path) never shows a value from an earlier entry
            let ae = at_entry.entry(fi).or_insert_with(|| early_stores(f).1);
            if !load_after_store(f, ae, d) {
                continue;
            }
            if let Some(p) = funcs.get_mut(&f.id) {
                let r = p.mods.get(&d).copied().unwrap_or(Rep::V);
                p.local_mods.insert(d, r);
            }
        }
    }
    // hinted clones
    let mut clones = Vec::new();
    let lcs_owned;
    let lcs: &FxHashSet<DeclId> = if dry_runs.iter().any(|d| d.3) {
        if let Some(sc) = g.ctr_scan.get() {
            &sc.lc
        } else {
            lcs_owned = hot::loop_callees(g);
            &lcs_owned
        }
    } else {
        lcs_owned = FxHashSet::default();
        &lcs_owned
    };
    let generic_clone = contract::mode() == 1 && contract::on_fail_generic();
    let built: Vec<_> = dry_runs
        .par_iter()
        .filter_map(|(fi, kinds, vals, auto)| {
            let f = &g.funcs[*fi as usize];
            let orig_sig = &sigs[*fi as usize];
            let params = (0..f.nparams as usize)
                .map(|i| {
                    if kinds[i] == 0 {
                        return orig_sig.params[i];
                    }
                    let av = f.blocks.iter().flat_map(|b| b.insts.iter()).find(|x| matches!(x.op, Op::Param(n) if n as usize == i)).map(|x| vals[x.dst as usize].clone()).unwrap_or_default();
                    sig_rep(&av, opts)
                })
                .collect();
            let mut ret = AV::default();
            for b in &f.blocks {
                if let Term::Return(x) = b.term {
                    ret.join(&vals[x as usize]);
                }
            }
            let sig = Sig { params, ret: if ret.is_empty() { orig_sig.ret } else { sig_rep(&ret, opts) } };
            // (a hinted clone has no contract where a failed check would run the generic body: the clone is that body's copy)
            let (pred, _) = func_pred(*fi, vals, sig.clone(), generic_clone);
            let pay = if *auto {
                // (against the body the clone is a copy of: the generic one where the function has a contract — a contract's
                // predictions differ from the clone's everywhere without the clone being any better: pi got 74 such clones)
                Some(funcs.get(&f.id).and_then(|o| pspec::pays(f, o.ctr_generic.as_deref().unwrap_or(o), &pred, lcs.contains(&f.id)))?)
            } else {
                None
            };
            Some((*fi, kinds, sig, pred, *auto, pay))
        })
        .collect();
    // (declared / int32 clones: the best within the program's budget)
    let keep = pspec::select(&built.iter().map(|b| b.5).collect::<Vec<_>>());
    for (k, (fi, kinds, sig, pred, auto, _)) in built.into_iter().enumerate() {
        if !keep[k] {
            continue;
        }
        let f = &g.funcs[fi as usize];
        stats.hints_used += 1;
        let mut h = crate::driver::Fnv::new();
        h.field(&f.id.0.to_le_bytes()).field(b"ago-clone").field(format!("{kinds:?}").as_bytes());
        let id = DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0));
        if let Some(p) = funcs.get_mut(&f.id) {
            p.hint = Some(HintEntry { id, kinds: kinds.clone(), sig, auto });
        }
        clones.push(HintClone { orig: f.id, id, pred });
    }
    if std::env::var("TSN_V2_STATS").is_ok_and(|v| v == "guards") {
        // (printed by each solve: the one after inlining comes last; TSN_V2_GUARDS_OUT keeps only the last)
        let c = census::census(g, &funcs) + &integ::report(g);
        match std::env::var_os("TSN_V2_GUARDS_OUT") {
            Some(path) => {
                let _ = std::fs::write(path, c);
            }
            None => eprint!("{c}"),
        }
    }
    if super::collect::collecting() {
        eprint!("v2 solve: {}", integ::report(g));
    }
    let objproto_acc_all = !node_av(NK::Inh(INH_ALL)).is_empty();
    let objproto_acc_keys: FxHashSet<String> = if objproto_acc_all {
        FxHashSet::default()
    } else {
        g.keys
            .iter()
            .enumerate()
            .filter_map(|(ki, k)| g.nid.get(&NK::Inh((ki as u32) | INH_ACC_BIT)).is_some_and(|&n| !g.nodes[n as usize].is_empty()).then(|| k.clone()))
            .collect()
    };
    let gen_proto_intact = !objproto_acc_all
        && ["next", "throw", "return", "@@iterator", "Symbol.iterator"].iter().all(|k| {
            g.key_ix.get(*k).is_none_or(|&ki| {
                node_av(NK::Inh(ki)).is_empty() && node_av(NK::Inh(ki | INH_ACC_BIT)).is_empty()
            })
        });
    Predictions { funcs, clones, stats, hint_notes: Vec::new(), calls: FxHashMap::default(), repeated: None, loop_callees: None, objproto_acc_all, objproto_acc_keys, gen_proto_intact, rcon_stats: rcon::BudgetStats::default() }
}

/// `o[k](...)` the solve models as an element read and a call (`transfer`), LIR as one (IPred::Arr): every receiver an
/// array site, the key a number
fn arr_elem_call(g: &G, o: &AV, k: &AV) -> bool {
    !o.top && o.prim == 0 && !o.objs.is_empty() && k.only_num() && o.objs.iter().all(|&s| matches!(g.sites[s as usize], SiteKind::Arr))
}

/// A hole can read an inherited object with a different layout. Even a clean
/// array can contain such a value copied from a second array, so check the
/// whole solve before using an indexed load to establish an instance proof.
fn clean_index_prototypes(g: &G) -> bool {
    let intact = |k| g.nid.get(&NK::Inh(k)).is_none_or(|&n| g.nodes[n as usize].is_empty());
    // The seal table can permit replacement of the array methods that feed
    // element facts (e.g. push), even without an indexed prototype write.
    g.opts.seal && g.seal_keys.proto.is_empty() && intact(INH_NUM) && intact(INH_ALL) && intact(INH_ACC)
        && g.funcs.iter().enumerate().all(|(fi, f)| f.blocks.iter().flat_map(|b| &b.insts).all(|i| match &i.op {
            Op::SetProp(_, k, _) => k != "__proto__",
            Op::CallMethod(_, k, ..) => k != "setPrototypeOf",
            // A computed assignment to an array may invoke the __proto__ setter.
            Op::SetElem(o, k, _) => {
                let a = &g.vals[fi][*o as usize];
                let key = &g.vals[fi][*k as usize];
                (key.only_num() && !key.ext) || !a.objs.iter().any(|&s| matches!(g.sites[s as usize], SiteKind::Arr))
            }
            _ => true,
        }))
}

/// A successful generic field read excludes undefined, but does not check the
/// receiver's layout. Only start a proof at a direct numeric load from known
/// array literals with their original prototypes.
fn clean_instance_index(g: &G, fi: u32, avs: &[AV], v: ValId) -> bool {
    let Some(Op::GetElem(o, k)) = g.def_inst(fi, v).map(|i| &i.op) else { return false };
    let (a, key) = (&avs[*o as usize], &avs[*k as usize]);
    !a.ext && !key.ext && arr_elem_call(g, a, key)
        && a.objs.iter().all(|&s| g.lit_arr[s as usize] && !g.esc[s as usize] && !g.unsealed[s as usize] && !g.integ.contains(&s))
}

/// `generic`: without the function's `this` contract (a constructor's inline capacity stays)
#[allow(clippy::too_many_arguments)]
fn func_pred(g: &G, fi: u32, avs: &[AV], sig: Sig, sigs: &[Sig], names: &FxHashMap<&str, u32>, co: &FxHashMap<(u32, ValId), u32>, opts: Opts, generic: bool, clean_prototypes: bool) -> (FuncPred, Stats) {
    g.pin_natives(fi);
    let f = &g.funcs[fi as usize];
    let mut st = Stats::default();
    let ranges = if opts.int { local_ranges(f, avs) } else { vec![Range::ANY; f.tys.len()] };
    let mut reps: Vec<Rep> = (0..f.tys.len()).map(|v| rep_of(f, v as ValId, &avs[v], ranges[v], opts)).collect();
    if opts.int && opts.narrow {
        int_where_it_pays(f, &mut reps);
    }
    let mut insts = BTreeMap::new();
    let mut callee_sigs = BTreeMap::new();
    let mut pure_loads = std::collections::BTreeSet::new();
    let mut null_loads = std::collections::BTreeSet::new();
    let mut pins = std::collections::BTreeSet::new();
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        if let Some(&s) = g.cls.static_def_at.get(&(fi, i.dst))
            && g.esc[s as usize]
            && let Some(k) = g.cls.key.get(&(fi, i.dst))
            && let Some(&ki) = g.key_ix.get(k)
            && g.cstatic_now(s, ki)
        {
            pins.insert(i.dst);
        }
    }
    let mut ro_mark = std::collections::BTreeSet::new();
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        if let Op::NewObj(..) = i.op
            && let Some(&s) = g.site_at.get(&(fi, i.dst))
            && g.leak[s as usize]
            && !g.esc[s as usize]
        {
            ro_mark.insert(i.dst);
        }
    }
    let mut lit_far = std::collections::BTreeSet::new();
    if f.blocks.iter().any(|b| b.insts.iter().any(|i| matches!(i.op, Op::NewObj(..)))) {
        for (b, d) in f.blocks.iter().zip(hot::loop_depth(f)) {
            if d == 0 {
                lit_far.extend(b.insts.iter().filter(|i| matches!(i.op, Op::NewObj(..))).map(|i| i.dst));
            }
        }
    }
    // uses of each value (for scalar replacement)
    let mut uses: FxHashMap<ValId, Vec<(&Op, ValId)>> = FxHashMap::default();
    let mut term_used: FxHashSet<ValId> = FxHashSet::default();
    for b in &f.blocks {
        for i in &b.insts {
            for_each_operand(&i.op, |o| {
                uses.entry(o).or_default().push((&i.op, i.dst));
            });
        }
        match &b.term {
            Term::Jump(_, a) => term_used.extend(a.iter().copied()),
            Term::Branch(c, _, ta, _, ea) => {
                term_used.insert(*c);
                term_used.extend(ta.iter().copied());
                term_used.extend(ea.iter().copied());
            }
            Term::Return(x) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } => {
                term_used.insert(*x);
            }
            Term::Throw(x, e, _) => {
                term_used.insert(*x);
                if let mir::Exc::To(_, a) = e {
                    term_used.extend(a.iter().copied());
                }
            }
            Term::Unreachable => {}
        }
        // exception-edge arguments are uses too
        for i in &b.insts {
            if let mir::Exc::To(_, a) = &i.exc {
                term_used.extend(a.iter().copied());
            }
        }
    }
    let shape_of = |s: u32| -> Option<&Shape> {
        match &g.sites[s as usize] {
            SiteKind::Obj(Some(sh), _) => Some(sh),
            _ => None,
        }
    };
    // a receiver's prediction for key k: proven slot, guard list, or nothing
    let prop_pred = |o: ValId, k: &str| -> Option<IPred> {
        let a = &avs[o as usize];
        if opts.shapes && !a.top && a.objs.is_empty() && a.prim == P_STR && k == "length" {
            return Some(IPred::StrLen);
        }
        // (a site that may be frozen has another hidden class then: the inline cache reads it, the generic path writes it)
        if !opts.shapes || a.top || a.objs.is_empty() || a.objs.iter().any(|s| g.integ.contains(s)) {
            return None;
        }
        if a.objs.iter().all(|&s| matches!(g.sites[s as usize], SiteKind::Arr)) && a.prim == 0 && k == "length" {
            return Some(IPred::Arr);
        }
        if k == "length" && class::ta_len_intact(g, a) {
            return Some(IPred::TaLen);
        }
        let mut shapes: Vec<(Shape, u32)> = Vec::new();
        let mut all_sealed = a.prim == 0;
        for &s in &a.objs {
            match shape_of(s) {
                Some(sh) => {
                    let slot = sh.slot(k)?; // a key the literal lacks: generic
                    if g.unsealed[s as usize] {
                        all_sealed = false;
                    }
                    if !shapes.iter().any(|(x, _)| x == sh) {
                        shapes.push((sh.clone(), slot));
                    }
                }
                None => return None,
            }
        }
        shapes.sort();
        if all_sealed && shapes.len() == 1 {
            Some(IPred::Slot(shapes[0].0.clone(), shapes[0].1))
        } else if shapes.len() <= 4 {
            Some(IPred::Guard(shapes))
        } else {
            None
        }
    };
    let single_callee = |fv: &AV| -> Option<u32> {
        if fv.top || fv.prim != 0 || fv.objs.is_empty() {
            return None;
        }
        let mut t = None;
        for &s in &fv.objs {
            match g.sites[s as usize] {
                SiteKind::Closure(x) if t.is_none() || t == Some(x) => t = Some(x),
                _ => return None,
            }
        }
        // [[Call]] of a class constructor throws, a rest parameter collects the arguments: only through the generic entry
        // lib methods are reached through Array.prototype, which the program may change: never a proven target
        t.filter(|&x| {
            let f = &g.funcs[x as usize];
            !f.rest && !is_gen(f) && matches!(f.kind, FnKind::Normal | FnKind::Arrow | FnKind::Method) && !g.lib.by_func.contains_key(&x)
        })
    };
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        if let Op::TypeChk(x, c) = &i.op
            && c.kind == super::types::Kind::Assume
        {
            let a = &avs[*x as usize];
            let proven = match super::assume::parse(&c.desc) {
                Some(super::assume::Asm::Prim(_, true)) => a.only_num() && a.num.int && a.num.lo >= I32_MIN && a.num.hi <= I32_MAX,
                Some(super::assume::Asm::Prim(tf, false)) => a.within(tf),
                Some(super::assume::Asm::Fn(d)) => {
                    !a.top && a.prim == 0 && !a.objs.is_empty() && g.fidx.get(&DeclId(d)).is_some_and(|&t| a.objs.iter().all(|&s| g.sites[s as usize] == SiteKind::Closure(t)))
                }
                Some(super::assume::Asm::Hc(_)) => {
                    !a.top && a.prim == 0 && !a.objs.is_empty() && a.objs.iter().all(|&s| !g.esc[s as usize] && !g.unsealed[s as usize] && !g.integ.contains(&s) && matches!(&g.sites[s as usize], SiteKind::Obj(Some(_), _)))
                }
                _ => false,
            };
            if proven {
                insts.insert(i.dst, IPred::TyProven);
            }
        } else if let Op::TypeChk(_, c) = &i.op
            && c.kind == super::types::Kind::Hint
        {
            insts.insert(i.dst, IPred::TyPass);
        } else if let Op::TypeChk(x, c) = &i.op {
            if !class::field_ok(&g.cls, &g.fidx, c) {
                // (a field check the solve does not use: nothing, in every mode)
                insts.insert(i.dst, IPred::TyPass);
            } else if c.tf != 0 && avs[*x as usize].within(c.tf) || c.kind == super::types::Kind::Recv && !avs[*x as usize].top {
                insts.insert(i.dst, IPred::TyProven);
            } else if !c.mode.debug() && avs[*x as usize].unchecked(c) {
                insts.insert(i.dst, IPred::TyPass);
            }
        }
    }
    // scalar replacement first: its field accesses take precedence over shape predictions
    for b in &f.blocks {
        for i in &b.insts {
            match &i.op {
                Op::NewObj(keys, vals) if opts.sr && !is_gen(f) && !keys.is_empty() && keys.len() <= 32 => {
                    // scalar replacement: the object's value is only the receiver of [[Get]]/[[Set]] of its own keys
                    let s = g.site_at[&(fi, i.dst)];
                    let Some(sh) = shape_of(s) else { continue };
                    if term_used.contains(&i.dst) || vals.contains(&i.dst) {
                        continue;
                    }
                    let ok = uses.get(&i.dst).is_none_or(|us| {
                        us.iter().all(|(op, _)| match op {
                            Op::GetProp(o, k) => *o == i.dst && sh.slot(k).is_some(),
                            Op::SetProp(o, k, v) => *o == i.dst && *v != i.dst && sh.slot(k).is_some(),
                            _ => false,
                        })
                    });
                    if ok {
                        insts.insert(i.dst, IPred::SrNew);
                        for (op, d) in uses.get(&i.dst).map(|v| v.as_slice()).unwrap_or(&[]) {
                            if let Op::GetProp(_, k) | Op::SetProp(_, k, _) = op {
                                insts.insert(*d, IPred::SrField(sh.slot(k).unwrap()));
                            }
                        }
                        st.sr += 1;
                    }
                }
                _ => {}
            }
        }
    }
    if opts.sr && !is_gen(f) {
        st.sr += sr::sr_phis(f, &uses, &mut insts);
    }
    let contract = if generic && !g.cls.init.contains_key(&fi) { None } else { contract::apply(g, fi, &mut insts, &mut pure_loads, &mut callee_sigs, sigs, &mut st) };
    let loop_depths: std::cell::OnceCell<Vec<u32>> = std::cell::OnceCell::new();
    let getter_sites = std::cell::OnceCell::new();
    // An indexed read can yield an instance or undefined. A successful [[Get]] rules out
    // undefined for that SSA value on normal paths. The read may use the generic fallback,
    // so prove each field independently, including writability for stores.
    let mut checked_reads = FxHashMap::<ValId, usize>::default();
    let slot_dom = std::cell::OnceCell::new();
    let fm = f;   // (`f` is a value id inside the Construct arm)
    for (bi, b) in f.blocks.iter().enumerate() {
        let has_handler = std::cell::OnceCell::new();
        let mut inst_slot = |i: &mir::Inst, o: ValId, k: &str| {
            let a = &avs[o as usize];
            let write = matches!(i.op, Op::SetProp(..) | Op::Class(mir::ClassOp::DefineField, _));
            if a.prim != P_UNDEF || !matches!(i.op, Op::GetProp(..) | Op::SetProp(..)) {
                return class::inst_slot(g, fi, a, k, write);
            }
            let &[site] = a.objs.as_slice() else { return None };
            if !clean_prototypes || a.top || a.ext || is_gen(f) || !g.cls.inst.contains(&site) {
                return None;
            }
            let (ct, slot, true) = class::inst_slot(g, fi, &AV::site(site), k, write)? else { return None };
            if checked_reads.get(&o).is_some_and(|&prior| prior == bi || slot_dom.get_or_init(|| Dom::new(f)).dominates(prior, bi)) {
                return Some((ct, slot, true));
            }
            // Block dominance alone cannot exclude an exceptional edge bypassing the read.
            if write || !matches!(i.exc, mir::Exc::Ret)
                || *has_handler.get_or_init(|| b.insts.iter().any(|j| matches!(j.exc, mir::Exc::To(..))))
                || !clean_instance_index(g, fi, avs, o)
            {
                return None;
            }
            checked_reads.insert(o, bi);
            Some((ct, slot, false))
        };
        for i in &b.insts {
            if insts.contains_key(&i.dst) {
                continue;
            }
            if opts.alloc {
                let ik = match &i.op {
                    Op::GetProp(o, k) | Op::SetProp(o, k, _) => Some((*o, k.clone())),
                    Op::Class(mir::ClassOp::DefineField, xs) => g.cls.key.get(&(fi, i.dst)).map(|k| (xs[0], k.clone())),
                    Op::Class(mir::ClassOp::PrivGet(d), xs) if !g.cls.priv_acc.contains(d) => Some((xs[0], class::priv_key(*d))),
                    Op::Class(mir::ClassOp::PrivSet(d), xs) if !g.cls.priv_acc.contains(d) && !g.cls.priv_method.contains(d) => Some((xs[0], class::priv_key(*d))),
                    _ => None,
                };
                if let Some((o, k)) = ik
                    && let Some((ct, slot, proven)) = inst_slot(i, o, &k)
                {
                    insts.insert(i.dst, IPred::InstSlot(g.funcs[ct as usize].id, slot, proven));
                    if proven {
                        st.slot += 1;
                    } else {
                        st.guard += 1;
                    }
                    continue;
                }
            }
            match &i.op {
                Op::GetProp(o, k) | Op::SetProp(o, k, _) => match prop_pred(*o, k) {
                    Some(p) => {
                        match p {
                            IPred::Slot(..) | IPred::Arr | IPred::TaLen => st.slot += 1,
                            _ => st.guard += 1,
                        }
                        insts.insert(i.dst, p);
                    }
                    None => {
                        st.generic_prop += 1;
                        if opts.pic && matches!(i.op, Op::GetProp(..)) && !is_index_key(k) && { let a = &avs[*o as usize]; a.top || !a.objs.is_empty() } {
                            let a = &avs[*o as usize];
                            let p = if opts.cha && !g.cls.getter_keys.is_empty() && !crate::types::mode().debug()
                                && let Some(gs) = class::getter_guess(g, a, k)
                                && let Some(t) = single_callee(&gs)
                                && !reach::never_called(g, t) && let Some(field) = class::getter_field(&g.funcs[t as usize])
                                && getter_sites.get_or_init(|| hot::getter_sites(f, loop_depths.get_or_init(|| hot::loop_depth(f))))[bi]
                            {
                                IPred::GetterField(g.funcs[t as usize].id, field.to_owned())
                            } else if opts.fcha && class::proto_held(g, a, k) {
                                IPred::ProtoICP
                            } else {
                                IPred::ProtoIC
                            };
                            insts.insert(i.dst, p);
                        }
                    }
                },
                Op::GetElem(o, _) | Op::SetElem(o, _, _) => {
                    let a = &avs[*o as usize];
                    // (the in-bounds store of a proven array tests no integrity level: not on an array Object.freeze / seal /
                    // preventExtensions may reach, `integrity_call`)
                    // (nor on an escaped array when code the solve does not follow may freeze one: predict_integ.rs)
                    let integ_store = matches!(i.op, Op::SetElem(..)) && a.objs.iter().any(|s| g.integ.contains(s) || (g.untracked_integ.is_some() && g.esc[*s as usize]));
                    if opts.shapes && !a.top && a.prim == 0 && !a.objs.is_empty() && !integ_store && a.objs.iter().all(|&s| matches!(g.sites[s as usize], SiteKind::Arr)) {
                        // a store also needs its own value proven a number (it is converted to a double unchecked)
                        let num_val = match &i.op {
                            Op::SetElem(_, _, v) => avs[*v as usize].only_num(),
                            _ => true,
                        };
                        insts.insert(i.dst, if num_val && a.objs.iter().all(|&s| g.f64_site(s)) { IPred::ArrF64 } else { IPred::Arr });
                    } else if opts.shapes
                        && !a.top
                        && a.prim != 0
                        && a.prim & !(P_UNDEF | P_NULL) == 0
                        && !a.objs.is_empty()
                        && !integ_store
                        && a.objs.iter().all(|&s| matches!(g.sites[s as usize], SiteKind::Arr))
                    {
                        insts.insert(i.dst, IPred::ArrMaybe);
                    } else if opts.unbox && pspec::strelem() && matches!(i.op, Op::GetElem(..)) && !a.top && a.objs.is_empty() && a.prim == P_STR && {
                        let Op::GetElem(_, k) = &i.op else { unreachable!() };
                        avs[*k as usize].only_num()
                    } {
                        insts.insert(i.dst, IPred::StrElem);
                    } else if opts.shapes
                        && let Some(ek) = ta::kind(g, a)
                    {
                        insts.insert(i.dst, IPred::Ta(ek));
                    }
                }
                Op::Construct(f, _, _, text) if opts.alloc && text != "Super constructor" => {
                    if let Some((ct, keys)) = class::new_inst(g, &avs[*f as usize]) {
                        insts.insert(i.dst, IPred::NewInst(g.funcs[ct as usize].id, keys));
                        callee_sigs.insert(g.funcs[ct as usize].id, sigs[ct as usize].clone());
                    } else if let Some((ct, keys)) = class::new_inst_g(g, &avs[*f as usize])
                        && loop_depths.get_or_init(|| hot::loop_depth(fm))[bi] > 0  // (a guarded NewInst only in a loop: pi .text)
                    {
                        insts.insert(i.dst, IPred::NewInstG(g.funcs[ct as usize].id, keys));
                        callee_sigs.insert(g.funcs[ct as usize].id, sigs[ct as usize].clone());
                    }
                }
                Op::NewObj(..) if opts.alloc => {
                    // NewLit allocates uninitialized storage and must fill every slot.
                    // Duplicate keys write the same slot twice and leave spare capacity.
                    // Let the ordinary literal builder handle those ordered writes.
                    if let Some(sh) = shape_of(g.site_at[&(fi, i.dst)])
                        && sh.keys.len() == sh.cap as usize
                    {
                        insts.insert(i.dst, IPred::NewLit(sh.clone()));
                    }
                }
                Op::NewArr(xs) if opts.shapes && g.f64_site(g.site_at[&(fi, i.dst)]) && xs.iter().all(|&x| avs[x as usize].only_num()) => {
                    insts.insert(i.dst, IPred::NewArrF64);
                }
                Op::Global(n) if opts.pin && g.global_fixed_ro(n) && pins::GLOBALS.contains(&n.as_str()) => {
                    pins::add_str(n);
                    insts.insert(i.dst, IPred::GPin);
                }
                Op::Call(fv, _, _) if opts.calls && opts.pin && g.global_direct(fi, *fv, None).is_some() => {
                    insts.insert(i.dst, IPred::GNative(g.global_direct(fi, *fv, None).unwrap()));
                    st.direct += 1;
                }
                Op::CallMethod(o, k, _, _) if opts.calls && opts.pin && g.global_direct(fi, *o, Some(k)).is_some() => {
                    insts.insert(i.dst, IPred::GNative(g.global_direct(fi, *o, Some(k)).unwrap()));
                    st.direct += 1;
                }
                Op::Call(fv, _, _) if opts.calls => {
                    let fa = &avs[*fv as usize];
                    let maybe = !fa.top && fa.prim != 0;
                    if let Some(t) = single_callee(&AV { prim: 0, ..fa.clone() }) {
                        let d = g.funcs[t as usize].id;
                        insts.insert(i.dst, if maybe { IPred::DirectMaybe(d) } else { IPred::Direct(d) });
                        callee_sigs.insert(d, sigs[t as usize].clone());
                        st.direct += 1;
                    } else if !fa.top && fa.prim == 0 && !generic && opts.inline && callg_on()
                        && let [a, b] = fa.objs.as_slice()
                        && predicate_guards_on()
                        && let Some(x) = single_callee(&AV::site(*a))
                        && let Some(y) = single_callee(&AV::site(*b))
                        && let Some((leaf, wrapper)) = predicate_pair(g, sigs, x, y)
                        && super::heat::hinted(f.id).is_none() && !super::heat::has_inner(f.id)
                        && (fi == wrapper || loop_depths.get_or_init(|| hot::loop_depth(fm))[bi] > 0)
                    {
                        let d = g.funcs[leaf as usize].id;
                        insts.insert(i.dst, IPred::GuardPredicate(d));
                        callee_sigs.insert(d, sigs[leaf as usize].clone());
                    } else if fa.top
                        && callg_on()
                        && let Some(t) = phi_closure(fm, *fv).and_then(|d| g.fidx.get(&d).copied())
                        && {
                            let x = &g.funcs[t as usize];
                            !x.rest && !is_gen(x) && matches!(x.kind, FnKind::Normal | FnKind::Arrow | FnKind::Method) && !g.lib.by_func.contains_key(&t)
                        }
                        && loop_depths.get_or_init(|| hot::loop_depth(fm))[bi] > 0
                    {
                        // (unknown, or one function's closures: guarded, in loops only — pi .text)
                        let d = g.funcs[t as usize].id;
                        insts.insert(i.dst, IPred::DirectGuard(d));
                        callee_sigs.insert(d, sigs[t as usize].clone());
                        st.direct += 1;
                    }
                }
                Op::CallMethod(o, k, args, _) if opts.calls && g.str_direct(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).is_some() => {
                    insts.insert(i.dst, IPred::StrNative(g.str_direct(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).unwrap()));
                    st.direct += 1;
                }
                // (Date / RegExp / array / collection natives behind a class test: where code runs between the method's [[Get]]
                // and the call (the arguments could give the receiver an own key), the load stays and the call is the generic
                // call of what it got: lir_mload.rs plan, lir_opt.rs. A string has no own key.)
                Op::CallMethod(o, k, args, _) if opts.calls && opts.strg && g.date_direct_maybe(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).is_some() => {
                    insts.insert(i.dst, IPred::DateMaybe(g.date_direct_maybe(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).unwrap()));
                }
                Op::CallMethod(o, k, args, _) if opts.calls && opts.strg && g.str_direct_maybe(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).is_some() => {
                    insts.insert(i.dst, IPred::StrMaybe(g.str_direct_maybe(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).unwrap()));
                }
                Op::CallMethod(o, k, args, _) if opts.calls && opts.strg && g.re_direct_maybe(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).is_some() => {
                    insts.insert(i.dst, IPred::StrMaybe(g.re_direct_maybe(&avs[*o as usize], k, &args.iter().map(|&a| &avs[a as usize]).collect::<Vec<_>>()).unwrap()));
                }
                // Math.max / Math.min of more arguments than math_direct folds (predict_natives.rs MATH_FOLD_MAX, 8): the native,
                // called directly
                Op::CallMethod(o, k, args, _)
                    if opts.calls && opts.pin && args.len() > 8 && (k == "max" || k == "min") && g.global_name(fi, *o) == Some("Math") && g.gobj_key_fixed_ro("Math", k) =>
                {
                    insts.insert(i.dst, IPred::GNative(if k == "max" { "tsn2_math_max" } else { "tsn2_math_min" }));
                    st.direct += 1;
                }
                Op::CallMethod(o, k, args, _) if opts.unbox && opts.numprim && g.math_direct(fi, *o, k, args.len()).is_some() => {
                    // (the inline forms of floor / ceil / trunc / round are about 50 bytes a call: in loops only)
                    let in_loop = loop_depths.get_or_init(|| hot::loop_depth(f)).get(bi).is_some_and(|d| *d > 0);
                    let f = g.math_direct(fi, *o, k, args.len()).unwrap();
                    let f = if in_loop { f } else { natives::math_out_of_line(f) };
                    // ToNumber runs no code
                    let prim = args.iter().all(|&x| {
                        let a = &avs[x as usize];
                        a.primitive() && a.prim != 0 && a.prim & (P_STR | P_BIG) == 0
                    });
                    insts.insert(i.dst, if prim { IPred::MathFn(f) } else { IPred::MathFnV(f) });
                }
                Op::CallMethod(o, k, args, _)
                    if opts.unbox && k == "charCodeAt" && args.len() == 1 && {
                        let (a, x) = (&avs[*o as usize], &avs[args[0] as usize]);
                        !a.top && a.objs.is_empty() && a.prim == P_STR && x.only_num() && g.str_fixed_ro("charCodeAt")
                    } =>
                {
                    insts.insert(i.dst, IPred::StrCharCode);
                }
                Op::CallMethod(o, k, args, _)
                    if opts.calls && k == "push" && args.len() == 1 && g.arr_direct_maybe(&avs[*o as usize], k).is_some() && {
                        let a = &avs[*o as usize];
                        let pk = g.key_ix.get("push").copied();
                        !a.top
                            && a.prim == 0
                            && !a.objs.is_empty()
                            && a.objs.iter().all(|&s| {
                                matches!(g.sites[s as usize], SiteKind::Arr)
                                    && !g.esc[s as usize]
                                    && pk.and_then(|ki| g.nid.get(&NK::Field(s, ki))).is_none_or(|&n| g.nodes[n as usize].is_empty())
                                    // computed-key writes: only number keys (`a[j] = x`, also 1.5 / -1 / NaN: never "push") when
                                    // the array site is not unsealed (set_elem / set mark every other key)
                                    && (!g.unsealed[s as usize] || g.nid.get(&NK::Dyn(s)).is_none_or(|&n| g.nodes[n as usize].is_empty()))
                            })
                    } =>
                {
                    let f64 = avs[args[0] as usize].only_num() && avs[*o as usize].objs.iter().all(|&s| g.f64_site(s));
                    insts.insert(i.dst, if f64 { IPred::ArrF64 } else { IPred::ArrPush });
                    st.direct += 1;
                }
                Op::CallMethod(o, k, _, _) if opts.calls && opts.strg && g.num_direct_maybe(&avs[*o as usize], k).is_some() => {
                    insts.insert(i.dst, IPred::StrMaybe(g.num_direct_maybe(&avs[*o as usize], k).unwrap()));
                }
                Op::CallMethod(o, k, args, _) if opts.calls && opts.strg && g.coll_direct_maybe(&avs[*o as usize], k, args.len()).is_some() => {
                    insts.insert(i.dst, IPred::StrMaybe(g.coll_direct_maybe(&avs[*o as usize], k, args.len()).unwrap()));
                }
                Op::CallMethod(o, k, args, _) if opts.calls && opts.strg && g.dv_get_maybe(&avs[*o as usize], k, args.len()).is_some() => {
                    insts.insert(i.dst, IPred::DvGet(g.dv_get_maybe(&avs[*o as usize], k, args.len()).unwrap()));
                }
                // (after ArrPush: a proven array's push stays inline)
                Op::CallMethod(o, k, _, _) if opts.calls && opts.strg && g.arr_direct_maybe(&avs[*o as usize], k).is_some() => {
                    insts.insert(i.dst, IPred::StrMaybe(g.arr_direct_maybe(&avs[*o as usize], k).unwrap()));
                }
                Op::CallMethod(o, k, args, _)
                    if opts.calls
                        && matches!(k.as_str(), "forEach" | "map" | "filter" | "reduce")
                        && args.len() == if k == "reduce" { 2 } else { 1 }   // reduce without an initial value: the native (first element, TypeError on empty)
                        && {
                            let a = &avs[*o as usize];
                            let pk = g.key_ix.get(k.as_str()).copied();
                            !a.top
                                && a.prim == 0
                                && !a.objs.is_empty()
                                && a.objs.iter().all(|&s| {
                                    matches!(g.sites[s as usize], SiteKind::Arr)
                                        && !g.esc[s as usize]
                                        && !g.unsealed[s as usize]
                                        && pk.and_then(|ki| g.nid.get(&NK::Field(s, ki))).is_none_or(|&n| g.nodes[n as usize].is_empty())
                                })
                        }
                        && single_callee(&avs[args[0] as usize]).is_some() =>
                {
                    let t = single_callee(&avs[args[0] as usize]).unwrap();
                    let d = g.funcs[t as usize].id;
                    insts.insert(i.dst, IPred::ArrIter(d));
                    callee_sigs.insert(d, sigs[t as usize].clone());
                    st.direct += 1;
                }
                Op::CallMethod(o, k, _, _)
                    if opts.calls
                        && opts.inline
                        && g.lib.holder.is_some()
                        && g.lib.by_key.contains_key(k.as_str())
                        && {
                            let a = &avs[*o as usize];
                            let ki = g.key_ix.get(k.as_str()).copied();
                            !a.top
                                && a.prim == 0
                                && !a.objs.is_empty()
                                && a.objs.iter().all(|&s| {
                                    matches!(g.sites[s as usize], SiteKind::Arr)
                                        && !g.esc[s as usize]
                                        && ki.and_then(|ki| g.nid.get(&NK::Field(s, ki))).is_none_or(|&n| g.nodes[n as usize].is_empty())
                                        && g.nid.get(&NK::Dyn(s)).is_none_or(|&n| g.nodes[n as usize].is_empty())
                                })
                        } =>
                {
                    let (t, _) = g.lib.by_key[k.as_str()];
                    insts.insert(i.dst, IPred::Proto(g.funcs[t as usize].id, g.lib.holder.unwrap()));
                }
                Op::CallMethod(o, k, args, _)
                    if opts.calls
                        && opts.inline
                        && opts.arrcb
                        && pins::ARR_CB.contains(&k.as_str())
                        && g.lib.guarded.contains_key(k.as_str())
                        && !args.is_empty()
                        && {
                            let a = &avs[*o as usize];
                            a.top || a.objs.iter().any(|&s| matches!(g.sites[s as usize], SiteKind::Arr))
                        } =>
                {
                    let t = g.lib.guarded[k.as_str()];
                    insts.insert(i.dst, IPred::ProtoG(g.funcs[t as usize].id));
                    // (a site that gets no copy calls the shared lib method directly: driver.rs cold_proto_g, ProtoDirect)
                    callee_sigs.insert(g.funcs[t as usize].id, sigs[t as usize].clone());
                }
                Op::CallMethodElem(o, k, _, _) if opts.shapes && arr_elem_call(g, &avs[*o as usize], &avs[*k as usize]) => {
                    // what an element read gives (as G::get_elem, read only: the solve is done)
                    let mut e = AV::default();
                    for &s in &avs[*o as usize].objs {
                        let ns = [NK::Elem(s), NK::Dyn(s)];
                        for n in ns.iter().filter_map(|k| g.nid.get(k)).chain(&g.site_nodes[s as usize]) {
                            e.join(&g.nodes[*n as usize]);
                        }
                        if g.esc[s as usize] {
                            e.join(&AV::top());
                        }
                    }
                    let p = match single_callee(&AV { prim: 0, ..e }) {
                        Some(t) if opts.calls => {
                            let d = g.funcs[t as usize].id;
                            callee_sigs.insert(d, sigs[t as usize].clone());
                            st.direct += 1;
                            IPred::DirectMaybe(d)
                        }
                        _ => IPred::Arr,
                    };
                    insts.insert(i.dst, p);
                }
                Op::CallMethod(o, k, _, _) if opts.calls => {
                    // the method value: own property of every receiver site, one function, receivers never escaped
                    let a = &avs[*o as usize];
                    if let Some(fv) = class::method_value(&g, a, k) {
                        // a method of class instances (predict_class.rs)
                        if let Some(t) = single_callee(&fv) {
                            let d = g.funcs[t as usize].id;
                            insts.insert(i.dst, IPred::Direct(d));
                            callee_sigs.insert(d, sigs[t as usize].clone());
                            st.direct += 1;
                            if cha_why_on() {
                                eprintln!("cha-direct\t{}\tv{}\t{k}\tvalue\tncap {}\tprim {:#x}", f.name, i.dst, g.funcs[t as usize].ncaptures, a.prim);
                            }
                            // proof rule (b): the method load is pure, and the target needs no environment
                            if opts.proofs && g.funcs[t as usize].ncaptures == 0 {
                                pure_loads.insert(i.dst);
                            }
                        }
                    } else if !a.top && a.prim == 0 && !a.objs.is_empty() && a.objs.iter().all(|&s| !g.esc[s as usize] && matches!(g.sites[s as usize], SiteKind::Obj(_, ref keys) if keys.iter().any(|x| x == k))) {
                        let mut fv = AV::default();
                        for &s in &a.objs {
                            if let Some(&ki) = g.key_ix.get(k.as_str()) {
                                if let Some(&n) = g.nid.get(&NK::Field(s, ki)) {
                                    fv.join(&g.nodes[n as usize]);
                                }
                            }
                            if let Some(&n) = g.nid.get(&NK::Dyn(s)) {
                                fv.join(&g.nodes[n as usize]);
                            }
                        }
                        if let Some(t) = single_callee(&fv) {
                            let d = g.funcs[t as usize].id;
                            insts.insert(i.dst, IPred::Direct(d));
                            callee_sigs.insert(d, sigs[t as usize].clone());
                            st.direct += 1;
                        }
                    } else if opts.cha
                        && let Some(fv) = class::method_cands(&g, a, k)
                        && let Some(t) = single_callee(&fv)
                    {
                        // CHA proof: every receiver that is an object (none escaped) finds this one function, its value is never
                        // anything else (no undefined: no miss); an undefined / null receiver throws at the method load (GetM),
                        // which stays
                        let d = g.funcs[t as usize].id;
                        insts.insert(i.dst, IPred::Direct(d));
                        callee_sigs.insert(d, sigs[t as usize].clone());
                        st.direct += 1;
                        if cha_why_on() {
                            eprintln!("cha-direct\t{}\tv{}\t{k}\tcands\tncap {}\tprim {:#x}\tliteral {}", f.name, i.dst, g.funcs[t as usize].ncaptures, a.prim, a.objs.iter().any(|&s| !(g.cls.inst.contains(&s) || g.cls.class.contains_key(&s))));
                        }
                        // (the load is then only the test of the receiver: class instances / prototypes / classes whose
                        // key is a data property all the way — method_cands — and a function that needs no environment)
                        if opts.proofs && g.funcs[t as usize].ncaptures == 0 && a.objs.iter().all(|&s| g.cls.inst.contains(&s) || g.cls.class.contains_key(&s)) {
                            if a.prim == 0 {
                                pure_loads.insert(i.dst);
                            } else {
                                null_loads.insert(i.dst);
                            }
                        }
                    }
                }
                Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr, a, b) if opts.unbox && opts.numprim => {
                    // (an empty value is unknown, never a proof: each operand must be non-empty)
                    let np = |v: &AV| v.primitive() && v.prim != 0 && v.prim & (P_STR | P_BIG) == 0;
                    let (x, y) = (&avs[*a as usize], &avs[*b as usize]);
                    if np(x) && np(y) && !(x.only_num() && y.only_num()) {
                        insts.insert(i.dst, IPred::NumPrim);
                    }
                }
                Op::Unary(UnOp::ToNumeric | UnOp::Plus, a) | Op::ToNum(a) if opts.unbox && opts.numprim => {
                    let x = &avs[*a as usize];
                    if x.primitive() && x.prim != 0 && x.prim & (P_STR | P_BIG) == 0 && !x.only_num() {
                        insts.insert(i.dst, IPred::NumPrim);
                    }
                }
                Op::CallDirect(d, _) => {
                    if let Some(&t) = g.fidx.get(d) {
                        callee_sigs.insert(*d, sigs[t as usize].clone());
                    }
                }
                _ => {}
            }
        }
    }
    // a built-in namespace object (`Math`, intact: predict_natives.rs) read only for calls made as C functions: no load
    let mut other_uses: FxHashSet<ValId> = term_used.iter().copied().collect();
    let math_loads: FxHashSet<ValId> = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .filter_map(|i| match (&i.op, insts.get(&i.dst)) {
            (Op::CallMethod(_, _, _, m), Some(IPred::MathFn(_) | IPred::MathFnV(_))) => *m,
            _ => None,
        })
        .collect();
    for b in &f.blocks {
        for i in &b.insts {
            let recv = match (&i.op, insts.get(&i.dst)) {
                (Op::CallMethod(o, ..), Some(IPred::MathFn(_) | IPred::MathFnV(_))) => Some(*o),
                (Op::LoadMethod(o, _), _) if math_loads.contains(&i.dst) => Some(*o),
                _ => None,
            };
            for_each_operand(&i.op, |v| {
                if Some(v) != recv {
                    other_uses.insert(v);
                }
            });
        }
    }
    for b in &f.blocks {
        for w in &b.insts {
            if let (Op::CallMethod(o, ..), Some(IPred::MathFn(_) | IPred::MathFnV(_))) = (&w.op, insts.get(&w.dst))
                && !other_uses.contains(o)
            {
                pure_loads.insert(*o);
            }
        }
    }
    // proof rule (b): a method [[Get]] whose value is not used (the load an inlined method call keeps) is pure
    if opts.proofs {
        for b in &f.blocks {
            for i in &b.insts {
                if let Op::GetProp(o, k) = &i.op
                    && matches!(insts.get(&i.dst), None | Some(IPred::ProtoIC | IPred::ProtoICP))
                    && !uses.contains_key(&i.dst)
                    && !term_used.contains(&i.dst)
                    && class::method_value(g, &avs[*o as usize], k).is_some_and(|v| !v.top && !v.is_empty())
                {
                    insts.remove(&i.dst);
                    pure_loads.insert(i.dst);
                }
            }
        }
    }
    // generic method calls (no proven target, no array specialization): the method load goes through the prototype-chain IC
    if opts.pic {
        for b in &f.blocks {
            for i in &b.insts {
                if let Op::CallMethod(o, k, _, _) = &i.op
                    && !insts.contains_key(&i.dst)
                    && !is_index_key(k)
                {
                    let a = &avs[*o as usize];
                    if !a.top && a.objs.is_empty() {
                        // a proven string's method that the solve could not call directly (a built-in prototype may have
                        // changed): the cache too, which has a string entry (`tsn2p_callm_cca`), as for an unknown receiver
                        if a.prim == P_STR && !pspec::all_off() {
                            insts.insert(i.dst, IPred::ProtoIC);
                        }
                        continue;
                    }
                    // the receivers' own class hierarchy (the solve called exactly that function), else the program's only
                    // function of that name (escaped, generic parameters)
                    let cha = if opts.cha { class::method_cands(g, a, k).and_then(|v| single_callee(&AV { prim: 0, ..v })) } else { None };
                    let fcha = cha.is_some() && opts.fcha && a.objs.iter().any(|&s| class::is_fsite(&g.cls, s));
                    match cha.or_else(|| names.get(k.as_str()).copied()).or_else(|| co.get(&(fi, i.dst)).copied().filter(|&x| a.top && names::direct_ok(g, sigs, opts, x))) {
                        Some(t) => {
                            let d = g.funcs[t as usize].id;
                            insts.insert(i.dst, if fcha { IPred::ProtoCha(d) } else { IPred::ProtoDirect(d) });
                            callee_sigs.insert(d, sigs[t as usize].clone());
                        }
                        None => {
                            if ic_why_on() {
                                eprintln!("v2 ic-why: {} .{}: recv {:?}", g.funcs[fi as usize].name, k, avs[*o as usize]);
                            }
                            insts.insert(i.dst, IPred::ProtoIC);
                            if cha_why_on() {
                                eprintln!("cha-why\t{}\tv{}\t{k}\t{}", f.name, i.dst, class::method_why(g, &avs[*o as usize], k));
                            }
                        }
                    }
                }
            }
        }
    }
    // slot kinds (rt/tsn2_kind.h): the slots of declared `number` fields whose read checks the solve uses
    let mut kinds: BTreeMap<ValId, Vec<u8>> = BTreeMap::new();
    if class::slot_kind_on() {
        let nf = g.num_fields.get_or_init(|| class::num_fields(g));
        if !nf.is_empty() {
            for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
                match (insts.get(&i.dst), &i.op) {
                    (Some(IPred::NewInst(d, keys)), _) => {
                        let ks: Vec<u8> = keys.iter().map(|k| nf.contains(&(d.0, k.clone())) as u8).collect();
                        if ks.contains(&1) {
                            kinds.insert(i.dst, ks);
                        }
                    }
                    (Some(IPred::InstSlot(d, _, _)), op) => {
                        let k = match op {
                            Op::GetProp(_, k) | Op::SetProp(_, k, _) => Some(k.clone()),
                            Op::Class(mir::ClassOp::DefineField, _) => g.cls.key.get(&(fi, i.dst)).cloned(),
                            _ => None,
                        };
                        if let Some(k) = k
                            && nf.contains(&(d.0, k))
                        {
                            kinds.insert(i.dst, vec![1]);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // parameter values take the signature's representation when it is narrower information than the local one would be
    for b in &f.blocks {
        for i in &b.insts {
            if let Op::Param(n) = i.op {
                let sr = sig.params[n as usize];
                if sr != Rep::V {
                    // the local rep may be an I64/I32 refinement of a F64 parameter: keep it only if it is the same kind
                    let lr = reps[i.dst as usize];
                    reps[i.dst as usize] = match (sr, lr) {
                        (Rep::F64, Rep::I32 | Rep::I64) => lr,
                        _ => sr,
                    };
                }
            }
        }
    }
    for (v, r) in reps.iter().enumerate() {
        if f.tys[v] == MTy::Cell {
            continue;
        }
        match r {
            Rep::I32 => st.i32 += 1,
            Rep::I64 => st.i64 += 1,
            Rep::F64 => st.f64 += 1,
            _ => {}
        }
    }
    // module variables kept unboxed (and single-value exact integer constants)
    let mut mods = BTreeMap::new();
    let mut const_mods = BTreeMap::new();
    if opts.unbox {
        for b in &f.blocks {
            for i in &b.insts {
                if let Op::LoadModVar(d) | Op::StoreModVar(d, _) = i.op {
                    if !g.initialized.contains(&d) {
                        continue;
                    }
                    let av = g.nid.get(&NK::Mod(d)).map(|&n| g.nodes[n as usize].clone()).unwrap_or_default();
                    let r = if av.only_num() {
                        if av.num.int && av.num.lo == av.num.hi {
                            const_mods.insert(d, av.num.lo);
                        }
                        if opts.int && av.num.is_i32() { Rep::I32 } else { Rep::F64 }
                    } else if av.only_bool() {
                        Rep::Bool
                    } else {
                        continue;
                    };
                    mods.insert(d, r);
                }
            }
        }
    }
    if opts.int && pspec::mode().int {
        pspec::int_charcodes(f, &mut reps, &mut insts);
        pspec::wrap_adds(f, &mut reps, &mut insts);
    }
    if opts.unbox && pspec::strelem() {
        pspec::str_elem_eqs(f, &mut insts);
    }
    let str_recv = str_receivers(f, avs);
    // operations on BigInts: by the checker's type of the operation (a hint: the operators test their operands) or by the solve
    let big: std::collections::BTreeSet<ValId> = if opts.big {
        f.blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .filter(|i| matches!(&i.op, Op::Bin(op, x, y) if (super::lir_big::arith(*op) || super::lir_big::cmp(*op)) && f.tys[*x as usize] == MTy::V && f.tys[*y as usize] == MTy::V
                && (i.hint == super::hir::HTy::Big || (avs[*x as usize].only_big() && avs[*y as usize].only_big()))))
            .map(|i| i.dst)
            .collect()
    } else {
        Default::default()
    };
    if bigdbg_on() {
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            if let Op::Bin(op, x, y) = &i.op {
                let d = |x: ValId| { let b = &avs[x as usize]; format!("{}{:x}", if b.top { "T" } else if !b.objs.is_empty() { "O" } else { "p" }, b.prim) };
                if [*x, *y, i.dst].iter().any(|v| avs[*v as usize].top || avs[*v as usize].prim & P_BIG != 0) {
                    eprintln!("bigdbg\t{}\t{:?}\t{}\t{}\t{}", f.name, op, d(*x), d(*y), d(i.dst));
                }
            }
        }
    }
    if primdbg_on() {
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            let (o, k, args): (ValId, &str, Vec<ValId>) = match &i.op {
                Op::CallMethod(o, k, a, _) => (*o, k.as_str(), a.clone()),
                Op::GetProp(o, k) => (*o, k.as_str(), vec![]),
                _ => continue,
            };
            let a = &avs[o as usize];
            if a.top || !a.objs.is_empty() || a.prim == 0 {
                continue;
            }
            let ar: Vec<String> = args.iter().map(|&x| { let b = &avs[x as usize]; format!("{}{:x}/{:?}", if b.top { "T" } else if !b.objs.is_empty() { "O" } else { "p" }, b.prim, reps[x as usize]) }).collect();
            eprintln!("primdbg\t{}\t{}\t{}\t{:x}\t{}\t{:?}", f.name, if matches!(i.op, Op::GetProp(..)) { "get" } else { "call" }, k, a.prim, ar.join(","), insts.get(&i.dst));
        }
    }
    let inst_cap = class::fctor_cap(g, fi).filter(|&c| c > f.inst_hint);
    let rest_iter = rest_iter_on()
        && g.opts.seal
        && !g.seal_keys.proto.contains("@@iterator")
        && g.nid.get(&NK::Inh(INH_ALL)).is_none_or(|&n| g.nodes[n as usize].is_empty())
        && ["@@iterator", "Symbol.iterator"].iter().all(|k| {
            g.key_ix.get(*k).is_none_or(|&ki| {
                g.nid.get(&NK::Inh(ki)).is_none_or(|&n| g.nodes[n as usize].is_empty())
                    && g.nid.get(&NK::Inh(ki | INH_ACC_BIT)).is_none_or(|&n| g.nodes[n as usize].is_empty())
            })
        });
    (FuncPred { reps, insts, sig, sigs: callee_sigs, mods, const_mods, local_mods: BTreeMap::new(), nothrow_calls: Default::default(), hint: None, ranges, pure_loads, null_loads, pins, ro_mark, lit_far, str_recv, traps: BTreeMap::new(), dead_blocks: Default::default(), dead_fn: false, inst_cap, check: false, contract, rcon: None, ctr_generic: None, kinds, stack: Default::default(), big, rest_iter, iter_literals: false, local_sets: false, getters: Default::default(), borrows: Default::default(), borrow_set: None }, st)
}

/// Result of a Number-or-BigInt operation (ToNumeric of the operands): a Number in `r`, or a BigInt when every operand may be
/// one (objects too: valueOf may return a BigInt): a BigInt meeting a Number throws.
fn numeric_result(a: &AV, b: Option<&AV>, r: Range, big: bool) -> AV {
    let may_big = |x: &AV| x.top || !x.objs.is_empty() || x.prim & P_BIG != 0;
    // an operand that is only ever a BigInt: the result is a BigInt (a Number on the other side throws)
    if big && (a.only_big() || b.is_some_and(|b| b.only_big())) && may_big(a) && b.is_none_or(may_big) {
        return AV::prim(P_BIG);
    }
    let mut v = AV::num(r);
    if may_big(a) && b.is_none_or(may_big) {
        v.prim |= P_BIG;
    }
    v
}

/// The values an operation reads.
/// FuncPred::str_recv
fn str_receivers(f: &mir::Func, avs: &[AV]) -> std::collections::BTreeSet<ValId> {
    let is_str = |x: ValId| {
        let a = &avs[x as usize];
        !a.top && a.objs.is_empty() && a.prim == P_STR
    };
    let mut r = std::collections::BTreeSet::new();
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        match &i.op {
            Op::LoadMethod(o, _) if is_str(*o) => {
                r.insert(i.dst);
            }
            Op::CallMethod(o, k, a, _) if k == "charCodeAt" && a.len() == 1 && is_str(*o) && avs[a[0] as usize].only_num() => {
                r.insert(i.dst);
            }
            _ => {}
        }
    }
    r
}

/// One instruction of cell_init_overwritten's start block before the store to cell `c`: Some(true) = allowed, nothing
/// reaches `c` through it; Some(false) = a held closure or cell escapes; None = the ordinary test decides.
fn cell_hold(op: &Op, dst: ValId, c: ValId, held: &mut Vec<ValId>, fresh: &mut Vec<ValId>) -> Option<bool> {
    let is_held = |x: &ValId| *x == c || held.contains(x);
    match op {
        Op::NewCell(x) if !is_held(x) => {
            fresh.push(dst);
            Some(true)
        }
        Op::MakeClosure(_, cells) if cells.iter().any(is_held) => {
            held.push(dst);
            Some(true)
        }
        Op::StoreCell(cc, x) if held.contains(x) => {
            if !fresh.contains(cc) {
                return Some(false);
            }
            fresh.retain(|f| f != cc);
            held.push(*cc);
            Some(true)
        }
        Op::StoreCell(_, _) | Op::LoadCell(_) => None,
        _ => {
            let ops = operands(op);
            fresh.retain(|f| !ops.contains(f));
            None
        }
    }
}

/// When a rest function's rest array only feeds BF-A elided `arguments` primitives (`ArgsLen`, `ArgAt`, `ArgElem`,
/// `ApplyArgs`, `ApplyArgsM`), returns `(rest_vals, positional_arity)` so `enter_fn` keeps the passed arguments unescaped.
pub(super) fn args_local_info(m: &mir::Func) -> Option<(FxHashSet<ValId>, u32)> {
    if !m.rest || m.nparams == 0 || m.gk != super::hir::GenKind::None {
        return None;
    }
    let mut set: FxHashSet<ValId> = FxHashSet::default();
    let mut consts: FxHashMap<ValId, u32> = FxHashMap::default();
    for b in &m.blocks {
        for i in &b.insts {
            if matches!(i.op, Op::Param(n) if n + 1 == m.nparams) {
                set.insert(i.dst);
            } else if let Op::Const(Const::Num(n)) = &i.op
                && (0.0..8.0).contains(n)
                && n.fract() == 0.0
            {
                consts.insert(i.dst, *n as u32);
            }
        }
    }
    if set.is_empty() {
        return Some((set, 0));
    }
    loop {
        let n = set.len();
        for b in &m.blocks {
            for (t, args) in mir::edges(b) {
                for (k, a) in args.iter().enumerate() {
                    if set.contains(a)
                        && let Some(&p) = m.blocks[t as usize].params.get(k)
                    {
                        set.insert(p);
                    }
                }
            }
        }
        if set.len() == n {
            break;
        }
    }
    let mut arity = 0u32;
    for b in &m.blocks {
        for i in &b.insts {
            match &i.op {
                Op::Prim(Prim::ArgsLen, xs) if xs.len() == 1 && set.contains(&xs[0]) => {}
                Op::Prim(Prim::ArgAt | Prim::ArgElem, xs) if xs.len() == 2 && set.contains(&xs[0]) && !set.contains(&xs[1]) => {
                    if let Some(&k) = consts.get(&xs[1]) {
                        arity = arity.max(k + 1);
                    }
                }
                Op::Prim(Prim::ApplyArgs, xs) if xs.len() == 3 && set.contains(&xs[2]) && !set.contains(&xs[0]) && !set.contains(&xs[1]) => {
                    arity = 8;
                }
                Op::Prim(Prim::ApplyArgsM, xs) if xs.len() == 4 && set.contains(&xs[3]) && !set.contains(&xs[0]) && !set.contains(&xs[1]) && !set.contains(&xs[2]) => {
                    arity = 8;
                }
                op => {
                    if operands(op).iter().any(|x| set.contains(x)) {
                        return None;
                    }
                }
            }
        }
        if let Term::Branch(x, ..) | Term::Return(x) | Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } = &b.term
            && set.contains(x)
        {
            return None;
        }
    }
    Some((set, arity))
}

/// Property reads `this.k` / `exports.k` in the pure entry prefix of a CommonJS module's `<module init>` function — before any
/// call, property write, or reassignment of `this`/`exports` can run. At that point `<CommonJS load>` has just allocated
/// `exports = {}` with no own properties and `[[Prototype]] = Object.prototype`, even if `exports` escapes later in the module.
pub(super) fn fresh_cjs_gets_of(
    funcs: &[mir::Func],
    fidx: &FxHashMap<DeclId, u32>,
    site_at: &FxHashMap<(u32, ValId), u32>,
) -> (FxHashMap<(u32, ValId), Vec<String>>, FxHashMap<(u32, ValId), u32>) {
    let mut call_counts: FxHashMap<DeclId, u32> = FxHashMap::default();
    let mut non_direct: FxHashSet<DeclId> = FxHashSet::default();
    let mut mod_stores: FxHashMap<DeclId, Vec<u32>> = FxHashMap::default();
    for (fi, f) in funcs.iter().enumerate() {
        let fi = fi as u32;
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            match &i.op {
                Op::CallDirect(d, _) => *call_counts.entry(*d).or_default() += 1,
                Op::FuncObj(d) | Op::MakeClosure(d, _) => {
                    non_direct.insert(*d);
                }
                Op::EvalMods(steps) => {
                    for s in steps {
                        non_direct.insert(s.func);
                    }
                }
                Op::StoreModVar(d, _) => mod_stores.entry(*d).or_default().push(fi),
                _ => {}
            }
        }
    }
    let mut out_gets: FxHashMap<(u32, ValId), Vec<String>> = FxHashMap::default();
    let mut out_loads: FxHashMap<(u32, ValId), u32> = FxHashMap::default();
    for (lfi, lf) in funcs.iter().enumerate() {
        if lf.name != "<CommonJS load>" {
            continue;
        }
        let lfi = lfi as u32;
        let mut ldef: FxHashMap<ValId, &Op> = FxHashMap::default();
        for i in lf.blocks.iter().flat_map(|b| b.insts.iter()) {
            ldef.insert(i.dst, &i.op);
        }
        // Verify `<CommonJS load>` allocates `exports: {}` and calls a unique `<module init>` function once.
        let s_exports = lf.blocks.iter().flat_map(|b| b.insts.iter()).find_map(|i| {
            if let Op::NewObj(ks, vs) = &i.op
                && let Some(pos) = ks.iter().position(|k| k == "exports")
                && let Some(Op::NewObj(eks, _)) = ldef.get(&vs[pos])
                && eks.is_empty()
            {
                site_at.get(&(lfi, vs[pos])).copied()
            } else {
                None
            }
        });
        let Some(s_exports) = s_exports else {
            continue;
        };
        let mut init_calls = lf.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| match &i.op {
            Op::CallDirect(d, a) if a.is_empty() => Some(*d),
            _ => None,
        });
        let (Some(init_did), None) = (init_calls.next(), init_calls.next()) else { continue };
        if call_counts.get(&init_did) != Some(&1) || non_direct.contains(&init_did) {
            continue;
        }
        let Some(&ifi) = fidx.get(&init_did) else { continue };
        let inf = &funcs[ifi as usize];
        if !inf.is_init || inf.blocks.is_empty() {
            continue;
        }
        let mut fresh_vars: FxHashSet<DeclId> = FxHashSet::default();
        for i in lf.blocks.iter().flat_map(|b| b.insts.iter()) {
            if let Op::StoreModVar(d, rhs) = &i.op
                && matches!(ldef.get(rhs), Some(Op::GetProp(_, k)) if k == "exports")
                && mod_stores.get(d).is_some_and(|fs| fs.iter().all(|&w| w == lfi || w == ifi) && fs.iter().filter(|&&w| w == lfi).count() == 1)
            {
                fresh_vars.insert(*d);
            }
        }
        if fresh_vars.is_empty() {
            continue;
        }
        let mut idef: FxHashMap<ValId, &Op> = FxHashMap::default();
        for i in inf.blocks.iter().flat_map(|b| b.insts.iter()) {
            idef.insert(i.dst, &i.op);
        }
        let is_fresh_get = |op: &Op| matches!(op, Op::GetProp(o, k) if k != "__proto__" && matches!(idef.get(o), Some(Op::LoadModVar(d)) if fresh_vars.contains(d)));
        let is_pure_factory_call = |op: &Op| -> bool {
            let fid = match op {
                Op::CallDirect(d, a) if a.is_empty() => Some(*d),
                Op::Call(cv, _, a) if a.is_empty() => match idef.get(cv) {
                    Some(Op::MakeClosure(d, _) | Op::FuncObj(d)) => Some(*d),
                    _ => None,
                },
                _ => None,
            };
            let Some(&pfi) = fid.as_ref().and_then(|d| fidx.get(d)) else { return false };
            let pf = &funcs[pfi as usize];
            !pf.is_init
                && pf.gk == super::hir::GenKind::None
                && pf.blocks.len() == 1
                && matches!(pf.blocks[0].term, Term::Return(_))
                && pf.blocks[0].insts.iter().all(|pi| {
                    !matches!(pi.exc, mir::Exc::To(..))
                        && matches!(
                            pi.op,
                            Op::Const(_) | Op::NewCell(_) | Op::LoadCell(_) | Op::StoreCell(..) | Op::MakeClosure(..) | Op::FuncObj(_)
                        )
                })
        };
        let keeps_clean = |op: &Op| match op {
            Op::Const(_)
            | Op::LoadModVar(_)
            | Op::NewCell(_)
            | Op::LoadCell(_)
            | Op::StoreCell(..)
            | Op::MakeClosure(..)
            | Op::FuncObj(_)
            | Op::Truthy(_)
            | Op::IsNullish(_)
            | Op::Unary(UnOp::Not | UnOp::Typeof, _)
            | Op::Bin(BinOp::StrictEq | BinOp::StrictNe, ..) => true,
            Op::StoreModVar(d, _) => !fresh_vars.contains(d),
            op => is_fresh_get(op) || is_pure_factory_call(op),
        };
        let mut clean_in: Vec<Option<bool>> = vec![None; inf.blocks.len()];
        clean_in[0] = Some(true);
        loop {
            let mut changed = false;
            for (bi, b) in inf.blocks.iter().enumerate() {
                let Some(mut c) = clean_in[bi] else { continue };
                if c {
                    for i in &b.insts {
                        if matches!(i.exc, mir::Exc::To(..)) || !keeps_clean(&i.op) {
                            c = false;
                            break;
                        }
                    }
                }
                for (t, _) in mir::edges(b) {
                    let t = t as usize;
                    let next = Some(clean_in[t].unwrap_or(true) && c);
                    if next != clean_in[t] {
                        clean_in[t] = next;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        // Collect all keys read by fresh_get instructions across clean blocks so any prior read's accessor invalidates later ones
        let mut all_prefix_keys: Vec<String> = Vec::new();
        for (bi, b) in inf.blocks.iter().enumerate() {
            if clean_in[bi] != Some(true) {
                continue;
            }
            for i in &b.insts {
                if matches!(i.exc, mir::Exc::To(..)) || !keeps_clean(&i.op) {
                    break;
                }
                if let Op::GetProp(_, k) = &i.op
                    && is_fresh_get(&i.op)
                    && !all_prefix_keys.contains(k)
                {
                    all_prefix_keys.push(k.clone());
                }
            }
        }
        for (bi, b) in inf.blocks.iter().enumerate() {
            if clean_in[bi] != Some(true) {
                continue;
            }
            for i in &b.insts {
                if matches!(i.exc, mir::Exc::To(..)) || !keeps_clean(&i.op) {
                    break;
                }
                if is_fresh_get(&i.op) {
                    out_gets.insert((ifi, i.dst), all_prefix_keys.clone());
                } else if let Op::LoadModVar(d) = &i.op
                    && fresh_vars.contains(d)
                {
                    out_loads.insert((ifi, i.dst), s_exports);
                }
            }
        }
    }
    (out_gets, out_loads)
}

#[derive(Clone)]
pub(crate) struct CondWrap {
    pub check_key: String,
    pub wrap_key: String,
}

/// Recognizes pure single-argument CJS/ESM interop wrappers of the form `(p0 && p0.<check_key>) ? p0 : { <wrap_key>: p0 }`
/// (such as TypeScript/Babel `__importDefault`) so `call_fn` models each call site without merging distinct module objects.
pub(crate) fn cond_wrap_of(f: &mir::Func) -> Option<CondWrap> {
    if is_gen(f)
        || f.is_init
        || !matches!(f.kind, super::hir::FnKind::Normal | super::hir::FnKind::Arrow | super::hir::FnKind::Method)
        || f.nparams != 1
        || f.rest
        || f.ncaptures != 0
        || f.blocks.is_empty()
        || f.blocks.len() > 8
        || !class::acyclic(f).into_iter().all(|b| b)
    {
        return None;
    }
    let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
    let mut p0: FxHashSet<ValId> = FxHashSet::default();
    for b in &f.blocks {
        for i in &b.insts {
            if matches!(i.exc, mir::Exc::To(..)) {
                return None;
            }
            def.insert(i.dst, &i.op);
            if matches!(i.op, Op::Param(0)) {
                p0.insert(i.dst);
            }
        }
    }
    if p0.is_empty() {
        return None;
    }
    let mut check_key: Option<String> = None;
    let mut wrap_key: Option<String> = None;
    let mut wrap_vals: FxHashSet<ValId> = FxHashSet::default();
    let mut get_blocks: FxHashSet<usize> = FxHashSet::default();
    for (bi, b) in f.blocks.iter().enumerate() {
        for i in &b.insts {
            match &i.op {
                Op::Param(0) | Op::Truthy(_) | Op::Unary(UnOp::Not, _) => {}
                Op::GetProp(o, ck) if bi > 0 && p0.contains(o) && ck != "__proto__" => {
                    if check_key.as_ref().is_some_and(|prev| prev != ck) {
                        return None;
                    }
                    check_key = Some(ck.clone());
                    get_blocks.insert(bi);
                }
                Op::NewObj(ks, vs) if ks.len() == 1 && vs.len() == 1 && p0.contains(&vs[0]) && ks[0] != "__proto__" && !is_index_key(&ks[0]) => {
                    if wrap_key.is_some() {
                        return None;
                    }
                    wrap_key = Some(ks[0].clone());
                    wrap_vals.insert(i.dst);
                }
                _ => return None,
            }
        }
    }
    let (Some(check_key), Some(wrap_key)) = (check_key, wrap_key) else { return None };
    // Verify entry block branches on `p0`'s truthiness and never reaches `GetProp` along the falsy arm.
    let Term::Branch(mut c0, bt, _, be, _) = f.blocks[0].term else { return None };
    let mut pol = true;
    for _ in 0..4 {
        match def.get(&c0) {
            Some(Op::Truthy(x)) => c0 = *x,
            Some(Op::Unary(UnOp::Not, x)) => {
                pol = !pol;
                c0 = *x;
            }
            _ => break,
        }
    }
    if !p0.contains(&c0) {
        return None;
    }
    let falsy_entry = if pol { be as usize } else { bt as usize };
    let mut reach_falsy = vec![false; f.blocks.len()];
    let mut st = vec![falsy_entry];
    while let Some(u) = st.pop() {
        if u >= f.blocks.len() || reach_falsy[u] {
            continue;
        }
        if get_blocks.contains(&u) {
            return None;
        }
        reach_falsy[u] = true;
        for (t, _) in mir::edges(&f.blocks[u]) {
            st.push(t as usize);
        }
    }
    // Verify all returns only yield `p0` or `NewObj([wrap_key], [p0])`.
    let mut incoming: Vec<Vec<Vec<ValId>>> = vec![Vec::new(); f.blocks.len()];
    for b in &f.blocks {
        for (t, a) in mir::edges(b) {
            incoming[t as usize].push(a.to_vec());
        }
    }
    let mut ret_ok: FxHashSet<ValId> = p0.union(&wrap_vals).copied().collect();
    loop {
        let prev = ret_ok.len();
        for (bi, b) in f.blocks.iter().enumerate() {
            if incoming[bi].is_empty() {
                continue;
            }
            for (k, &bp) in b.params.iter().enumerate() {
                if incoming[bi].iter().all(|a| a.get(k).is_some_and(|v| ret_ok.contains(v))) {
                    ret_ok.insert(bp);
                }
            }
        }
        if ret_ok.len() == prev {
            break;
        }
    }
    let mut saw_ret = false;
    for b in &f.blocks {
        match &b.term {
            Term::Jump(..) | Term::Branch(..) | Term::Unreachable => {}
            Term::Return(rv) if ret_ok.contains(rv) => saw_ret = true,
            _ => return None,
        }
    }
    saw_ret.then_some(CondWrap { check_key, wrap_key })
}

/// Per function, per value: true when nothing reads it — no operand of an instruction, of a terminator or of an exception
/// edge, except a store to a module variable that no function loads (an ES module's snapshot of a CommonJS export no
/// module imports).
fn unread_values(funcs: &[mir::Func]) -> Vec<Vec<bool>> {
    let mut loaded: FxHashSet<DeclId> = FxHashSet::default();
    for f in funcs {
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            if let Op::LoadModVar(d) = &i.op {
                loaded.insert(*d);
            } else if let Op::EvalMods(steps) = &i.op {
                for s in steps {
                    loaded.insert(s.flag);
                }
            }
        }
    }
    funcs
        .iter()
        .map(|f| {
            let mut un = vec![true; f.tys.len()];
            let mut used = |x: &ValId| {
                if let Some(u) = un.get_mut(*x as usize) {
                    *u = false;
                }
            };
            for b in &f.blocks {
                for i in &b.insts {
                    match &i.op {
                        Op::StoreModVar(d, _) if !loaded.contains(d) => {}
                        op => for_each_operand(op, |x| used(&x)),
                    }
                    if let mir::Exc::To(_, a) = &i.exc {
                        a.iter().for_each(&mut used);
                    }
                }
                match &b.term {
                    Term::Jump(_, a) => a.iter().for_each(&mut used),
                    Term::Branch(c, _, ta, _, ea) => std::iter::once(c).chain(ta.iter()).chain(ea.iter()).for_each(&mut used),
                    Term::Return(x) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } => used(x),
                    Term::Throw(x, e, _) => {
                        used(x);
                        if let mir::Exc::To(_, a) = e {
                            a.iter().for_each(&mut used);
                        }
                    }
                    Term::Unreachable => {}
                }
            }
            un
        })
        .collect()
}

fn build_def_loc(f: &mir::Func) -> Vec<(u32, u32)> {
    let mut loc = vec![(u32::MAX, 0u32); f.tys.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        for (ii, i) in b.insts.iter().enumerate() {
            if let Some(slot) = loc.get_mut(i.dst as usize) {
                *slot = (bi as u32, ii as u32);
            }
        }
    }
    loc
}

#[inline]
pub fn any_operand(op: &Op, mut f: impl FnMut(ValId) -> bool) -> bool {
    match op {
        Op::Const(_) | Op::Param(_) | Op::LoadModVar(_) | Op::EvalMods(_) | Op::EnvCell(_) | Op::EnvVal(_) | Op::FuncObj(_) | Op::This | Op::NewTarget | Op::Global(_) | Op::RegExpLit(..) | Op::CatchValue | Op::ResumeKind | Op::ResumeVal => false,
        Op::DelegateIter(x)
        | Op::Unary(_, x)
        | Op::Truthy(x)
        | Op::ToNum(x)
        | Op::ToStr(x)
        | Op::TypeChk(x, _)
        | Op::IsNullish(x)
        | Op::StoreModVar(_, x)
        | Op::NewCell(x)
        | Op::LoadCell(x)
        | Op::GetProp(x, _)
        | Op::LoadMethod(x, _) => f(*x),
        Op::Bin(_, a, b) | Op::GetElem(a, b) | Op::SetProp(a, _, b) | Op::StoreCell(a, b) | Op::LoadMethodElem(a, b) => f(*a) || f(*b),
        Op::DelegateStep(a, b, c) | Op::SetElem(a, b, c) => f(*a) || f(*b) || f(*c),
        Op::CallDirect(_, xs) | Op::Builtin(_, xs) | Op::NewArr(xs) | Op::MakeClosure(_, xs) | Op::Class(_, xs) | Op::Prim(_, xs) | Op::Native(_, xs) | Op::NewObj(_, xs) => xs.iter().copied().any(f),
        Op::Call(fv, t, xs) => f(*fv) || f(*t) || xs.iter().copied().any(f),
        Op::Construct(fv, xs, nt, _) => f(*fv) || xs.iter().copied().any(&mut f) || f(*nt),
        Op::CallMethod(o, _, xs, m) => f(*o) || xs.iter().copied().any(&mut f) || m.is_some_and(f),
        Op::CallMethodElem(o, k, xs, m) => f(*o) || f(*k) || xs.iter().copied().any(&mut f) || m.is_some_and(f),
    }
}

#[inline]
pub fn for_each_operand(op: &Op, mut f: impl FnMut(ValId)) {
    match op {
        Op::Const(_) | Op::Param(_) | Op::LoadModVar(_) | Op::EvalMods(_) | Op::EnvCell(_) | Op::EnvVal(_) | Op::FuncObj(_) | Op::This | Op::NewTarget | Op::Global(_) | Op::RegExpLit(..) | Op::CatchValue | Op::ResumeKind | Op::ResumeVal => {}
        Op::DelegateIter(x)
        | Op::Unary(_, x)
        | Op::Truthy(x)
        | Op::ToNum(x)
        | Op::ToStr(x)
        | Op::TypeChk(x, _)
        | Op::IsNullish(x)
        | Op::StoreModVar(_, x)
        | Op::NewCell(x)
        | Op::LoadCell(x)
        | Op::GetProp(x, _)
        | Op::LoadMethod(x, _) => f(*x),
        Op::Bin(_, a, b) | Op::GetElem(a, b) | Op::SetProp(a, _, b) | Op::StoreCell(a, b) | Op::LoadMethodElem(a, b) => {
            f(*a);
            f(*b);
        }
        Op::DelegateStep(a, b, c) | Op::SetElem(a, b, c) => {
            f(*a);
            f(*b);
            f(*c);
        }
        Op::CallDirect(_, xs) | Op::Builtin(_, xs) | Op::NewArr(xs) | Op::MakeClosure(_, xs) | Op::Class(_, xs) | Op::Prim(_, xs) | Op::Native(_, xs) | Op::NewObj(_, xs) => {
            for &x in xs {
                f(x);
            }
        }
        Op::Call(fv, t, xs) => {
            f(*fv);
            f(*t);
            for &x in xs {
                f(x);
            }
        }
        Op::Construct(fv, xs, nt, _) => {
            f(*fv);
            for &x in xs {
                f(x);
            }
            f(*nt);
        }
        Op::CallMethod(o, _, xs, m) => {
            f(*o);
            for &x in xs {
                f(x);
            }
            if let Some(m) = *m {
                f(m);
            }
        }
        Op::CallMethodElem(o, k, xs, m) => {
            f(*o);
            f(*k);
            for &x in xs {
                f(x);
            }
            if let Some(m) = *m {
                f(m);
            }
        }
    }
}

pub fn operands(op: &Op) -> Vec<ValId> {
    match op {
        Op::Const(_) | Op::Param(_) | Op::LoadModVar(_) | Op::EvalMods(_) | Op::EnvCell(_) | Op::EnvVal(_) | Op::FuncObj(_) | Op::This | Op::NewTarget | Op::Global(_) | Op::RegExpLit(..) | Op::CatchValue | Op::ResumeKind | Op::ResumeVal => vec![],
        Op::DelegateIter(x) => vec![*x],
        Op::DelegateStep(a, b, c) => vec![*a, *b, *c],
        Op::Unary(_, x) | Op::Truthy(x) | Op::ToNum(x) | Op::ToStr(x) | Op::TypeChk(x, _) | Op::IsNullish(x) | Op::StoreModVar(_, x) | Op::NewCell(x) | Op::LoadCell(x) => vec![*x],
        Op::GetProp(o, _) => vec![*o],
        Op::Bin(_, a, b) | Op::GetElem(a, b) | Op::SetProp(a, _, b) | Op::StoreCell(a, b) => vec![*a, *b],
        Op::SetElem(a, b, c) => vec![*a, *b, *c],
        Op::CallDirect(_, xs) | Op::Builtin(_, xs) | Op::NewArr(xs) | Op::MakeClosure(_, xs) | Op::Class(_, xs) | Op::Prim(_, xs) | Op::Native(_, xs) => xs.clone(),
        Op::NewObj(_, xs) => xs.clone(),
        Op::Call(f, t, xs) => [*f, *t].into_iter().chain(xs.iter().copied()).collect(),
        Op::Construct(f, xs, nt, _) => std::iter::once(*f).chain(xs.iter().copied()).chain(std::iter::once(*nt)).collect(),
        Op::CallMethod(o, _, xs, m) => std::iter::once(*o).chain(xs.iter().copied()).chain(*m).collect(),
        Op::CallMethodElem(o, k, xs, m) => [*o, *k].into_iter().chain(xs.iter().copied()).chain(*m).collect(),
        Op::LoadMethod(o, _) => vec![*o],
        Op::LoadMethodElem(o, k) => vec![*o, *k],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        let a = Range::new(0.0, 10.0);
        assert_eq!(range_bin(BinOp::Add, a, Range::exact(1.0)), Range::new(1.0, 11.0));
        assert!(!range_bin(BinOp::Mul, Range::new(-1.0, 1.0), Range::new(-1.0, 1.0)).int); // -0
        assert_eq!(range_bin(BinOp::Mod, a, Range::exact(7.0)), Range::new(0.0, 6.0));
        assert!(!range_bin(BinOp::Mod, Range::new(-4.0, 4.0), Range::exact(2.0)).int); // -4 % 2 = -0
        assert!(range_bin(BinOp::BitOr, Range::ANY, Range::ANY).is_i32());
        assert!(!Range::exact(-0.0).int);
        assert!(!Range::exact(0.5).int);
        assert_eq!(Range::new(3.0, 5.0).snap(), Range::new(1.0, I32_MAX));
    }
    #[test]
    fn field_checks_keep_double_loads_in_double_arithmetic() {
        use crate::types::{Kind, Mode, TChk};
        for (kind, mode, expected) in [
            (Kind::Field, Mode::On, [Rep::F64, Rep::F64]),
            (Kind::Field, Mode::Debug, [Rep::I32, Rep::I64]),
            (Kind::Assume, Mode::On, [Rep::I32, Rep::I64]),
        ] {
            let check = TChk {
                tf: P_NUM, kind, mode, known: false, off: 0, at: String::new(),
                desc: String::new(), exp: String::new(), field: Some((1, "n".into())),
            };
            let ops = [
                Op::Param(0), Op::GetProp(0, "n".into()), Op::TypeChk(1, Box::new(check)),
                Op::Const(Const::Num(7.0)), Op::Bin(BinOp::Mul, 2, 3), Op::Bin(BinOp::BitXor, 4, 3),
            ];
            let tys = ops.iter().map(mir::op_ty).collect();
            let insts = ops.into_iter().enumerate().map(|(i, op)| mir::Inst {
                dst: i as u32, op, hint: crate::hir::HTy::Other, exc: mir::Exc::None, src: u32::MAX,
            }).collect();
            let f = mir::Func {
                id: DeclId(2), name: "test".into(), kind: FnKind::Normal, nparams: 1, tys, is_init: false,
                blocks: vec![mir::Block { params: vec![], insts, term: Term::Return(5) }], rest: false,
                length: 1, inst_hint: 0, ncaptures: 0, gk: crate::hir::GenKind::None, locs: vec![],
            };
            let mut reps = [Rep::V, Rep::I32, Rep::I32, Rep::I32, Rep::I64, Rep::I32];
            int_where_it_pays(&f, &mut reps);
            assert_eq!(reps, [Rep::V, Rep::F64, expected[0], Rep::I32, expected[1], Rep::I32]);
        }
    }

    #[test]
    fn opts() {
        assert_eq!(Opts::parse("").unwrap(), Opts::ALL);
        assert_eq!(Opts::parse("none").unwrap(), Opts::NONE);
        let o = Opts::parse("-sr,-int").unwrap();
        assert!(!o.sr && !o.int && o.shapes);
        assert!(Opts::parse("none,+shapes").unwrap().shapes);
        assert!(Opts::parse("bogus").is_err());
        assert!(!Opts::parse("eager,noek").unwrap().ek);
    }

    /// A minimal typed array constructor, one exported function and its
    /// capture. Extra init instructions can use v3, the function object.
    fn embed_program(extra: Vec<Op>) -> (Vec<mir::Func>, Roots) {
        use crate::embed_sig::Ty;
        fn func(id: u64, name: &str, kind: FnKind, ops: Vec<Op>) -> mir::Func {
            let nparams = ops.iter().filter(|op| matches!(op, Op::Param(_))).count() as u32;
            let tys = ops.iter().map(mir::op_ty).collect();
            let term = Term::Return(ops.len() as u32 - 1);
            let insts = ops.into_iter().enumerate().map(|(i, op)| mir::Inst {
                dst: i as u32, op, hint: crate::hir::HTy::Other, exc: mir::Exc::None, src: u32::MAX,
            }).collect();
            mir::Func {
                id: DeclId(id), name: name.into(), kind, nparams, tys, is_init: kind == FnKind::Init,
                blocks: vec![mir::Block { params: vec![], insts, term }], rest: false,
                length: nparams, inst_hint: 0, ncaptures: 0, gk: crate::hir::GenKind::None, locs: vec![],
            }
        }
        let ctor = func(1, "Float32Array", FnKind::ClassBase, vec![
            Op::NewTarget, Op::Const(Const::Num(7.0)), Op::Native("__tsn2_ta_new".into(), vec![0, 1]),
        ]);
        let export = func(2, "update", FnKind::Normal, vec![
            Op::Param(0), Op::Param(1), Op::Param(2), Op::Param(3), Op::This,
            Op::SetElem(0, 1, 2), Op::GetElem(0, 1),
        ]);
        let mut init = vec![
            Op::MakeClosure(ctor.id, vec![]), Op::Class(mir::ClassOp::MakeClass { derived: false }, vec![0]),
            Op::Const(Const::Num(0.0)), Op::FuncObj(export.id), Op::Native(crate::embed::CAPTURE.into(), vec![2, 3]),
        ];
        init.extend(extra);
        init.push(Op::Const(Const::Undef));
        let init = func(3, "<module init>", FnKind::Init, init);
        let roots = Roots { inits: vec![init.id], exports: vec![(export.id, vec![Ty::F32, Ty::Handle, Ty::Number, Ty::Boolean])] };
        (vec![init, ctor, export], roots)
    }

    #[test]
    fn embed_capture_specializes_the_host_call() {
        use crate::lir::{self, LOp};
        use crate::lir_opt::OOp;
        let (funcs, roots) = embed_program(vec![]);
        let g = solve_program(&funcs, &roots, Opts::ALL, None).ok().unwrap();
        assert!(!g.fn_esc[2]);
        assert_eq!(g.vals[2][1..5], [AV::num(Range::U32), AV::num(Range::ANY), AV::prim(P_BOOL), AV::prim(P_UNDEF)]);
        let preds = finish(&g, Opts::ALL, &[]);
        let f = &funcs[2];
        let l = lir::specialize(f, &mut lir::Strings::default(), &preds.funcs[&f.id], &Default::default());
        crate::lir_verify::check(&l).unwrap();
        let ops = || l.blocks.iter().flat_map(|b| b.insts.iter().map(|i| &i.op));
        assert!(ops().any(|op| matches!(op, LOp::Opt(OOp::TaGet(_, _, 7, _)))));
        assert!(ops().any(|op| matches!(op, LOp::Opt(OOp::TaSet(_, _, _, 7)))));
        assert!(!ops().any(|op| matches!(op, LOp::GetElemV(..) | LOp::SetElemV(..))));
    }

    #[test]
    fn embed_string_length_requires_only_string_callers() {
        // The wrapper decodes a primitive string. A second JS caller can
        // pass an array to the same parameter, despite its TS annotation.
        for mixed in [false, true] {
            let extra = if mixed {
                vec![Op::NewArr(vec![]), Op::Call(3, 5, vec![5, 2, 2, 5])]
            } else {
                vec![]
            };
            let (mut funcs, mut roots) = embed_program(extra);
            roots.exports[0].1[3] = crate::embed_sig::Ty::String;
            funcs[2].blocks[0].insts[6].op = Op::GetProp(3, "length".into());
            let g = solve_program(&funcs, &roots, Opts::ALL, None).ok().unwrap();
            let arg = &g.vals[2][3];
            assert!(!arg.top);
            assert_eq!(arg.prim, P_STR);
            assert_eq!(arg.objs.len(), usize::from(mixed));
            let preds = finish(&g, Opts::ALL, &[]);
            let pred = &preds.funcs[&funcs[2].id];
            assert_eq!(matches!(pred.insts.get(&6), Some(IPred::StrLen)), !mixed);
        }
    }

    #[test]
    fn embed_call_joins_js_arguments_and_receiver() {
        let (funcs, roots) = embed_program(vec![
            Op::NewArr(vec![]), Op::Const(Const::Str("x".into())), Op::Call(3, 5, vec![5, 2, 6]),
        ]);
        let g = solve_program(&funcs, &roots, Opts::ALL, None).ok().unwrap();
        let v = &g.vals[2];
        assert!(!g.fn_esc[2] && !v[0].top);
        assert_eq!(v[0].objs.len(), 2);
        assert_eq!(ta::kind(&g, &v[0]), None);
        assert_eq!(v[2], AV::prim(P_NUM | P_STR));
        assert_eq!(v[3], AV::prim(P_BOOL | P_UNDEF));
        assert_eq!(v[4].prim, P_UNDEF);
        assert_eq!(v[4].objs, g.vals[0][5].objs);
    }

    #[test]
    fn embed_capture_does_not_mask_other_escapes() {
        let (funcs, roots) = embed_program(vec![
            Op::Global("globalThis".into()), Op::SetProp(5, "callback".into(), 3),
        ]);
        let g = solve_program(&funcs, &roots, Opts::ALL, None).ok().unwrap();
        assert!(g.fn_esc[2]);
        assert!(g.vals[2][..5].iter().all(|v| v.top));
    }

    #[test]
    fn guarded_predicate_budget_counts_direct_users_and_clones() {
        let leaf = DeclId(7);
        let caller = DeclId(9);
        let empty = FuncPred::none(&mir::Func {
            id: leaf, name: String::new(), nparams: 0, blocks: vec![], tys: vec![], is_init: false,
            kind: FnKind::Arrow, rest: false, inst_hint: 0, length: 0, ncaptures: 0,
            gk: crate::hir::GenKind::None, locs: vec![],
        });
        // Three requested guards, twelve existing direct users, one [[Call]]
        // entry. One more direct call from a clone must veto the whole target.
        for over in [false, true] {
            let mut preds = no_predictions(vec![]);
            preds.funcs.insert(leaf, empty.clone());
            let mut p = empty.clone();
            for v in 0..3 {
                p.insts.insert(v, IPred::GuardPredicate(leaf));
            }
            preds.funcs.insert(caller, p);
            let mut clone = empty.clone();
            for v in 0..12 + u32::from(over) {
                clone.insts.insert(v, IPred::Direct(leaf));
            }
            preds.clones.push(HintClone { orig: caller, id: DeclId(10), pred: clone });
            let selected = budget_predicates(&mut preds, &[]);
            assert_eq!(selected.contains(&leaf), !over);
            let sites = &preds.funcs[&caller].insts;
            assert_eq!(sites.len(), if over { 0 } else { 2 });
            assert!(sites.values().all(|i| *i == IPred::DirectGuard(leaf)));
        }
    }

    #[test]
    fn scc_order() {
        // 0 → 1 → 2 → 1, 0 → 3
        let e = vec![vec![1, 3], vec![2], vec![1], vec![]];
        let s = sccs(4, &e);
        assert_eq!(s, vec![vec![1, 2], vec![3], vec![0]]);
    }
}

#[path = "predict_inh.rs"]
mod inh;
use inh::num_text;

// Forge may move callers out of the translation unit after link(), so a forced
// inline would have no body. Keep the old dispatch in both split modes.
fn predicate_guards_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSN_BACKEND").as_deref() != Ok("forge")
        && std::env::var_os("TSN_V2_SPLIT").is_none()
        && !super::heat::on("o3") && super::heat::hot_align() == 0 && !super::fncount::on())
}

/// A two-target callback used either directly or through a small adapter. This
/// is only a cost test. CallG still tests the actual function code, reads that
/// closure's environment, and calls the original value on a miss.
fn predicate_pair(g: &G, sigs: &[Sig], a: u32, b: u32) -> Option<(u32, u32)> {
    let small = |x: u32| {
        let f = &g.funcs[x as usize];
        f.kind == FnKind::Arrow && f.nparams <= 4 && f.blocks.len() == 1
            && f.blocks[0].insts.len() <= 10 && matches!(f.blocks[0].term, Term::Return(_))
    };
    if !small(a) || !small(b) {
        return None;
    }
    [(a, b), (b, a)].into_iter().find(|&(leaf, adapter)| {
        let sig = &sigs[leaf as usize];
        let f = &g.funcs[leaf as usize];
        let w = &g.funcs[adapter as usize].blocks[0];
        sig.ret == Rep::Bool && sig.params.iter().all(|&r| r == Rep::V)
            && !crate::inline::skipped(&f.name) && super::heat::hinted(f.id).is_none() && !super::heat::has_inner(f.id)
            && w.insts.last().is_some_and(|i| matches!(i.op, Op::Call(..)) && matches!(w.term, Term::Return(v) if v == i.dst))
            && f.blocks[0].insts.iter().all(|i| matches!(i.op,
                Op::Param(_) | Op::EnvVal(_) | Op::EnvCell(_) | Op::LoadCell(_) | Op::Const(_)
                | Op::GetElem(..) | Op::GetProp(..) | Op::IsNullish(_) | Op::Truthy(_)
                | Op::Bin(BinOp::StrictEq | BinOp::StrictNe | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, ..)))
    })
}

/// A forced inline expands *all* direct references to the entry, including
/// its [[Call]] adapter. Count the callee once for that adapter and once per
/// call site (including plain calls and clones). Limit the additional guards
/// themselves to two per caller, with a deterministic whole-program budget.
pub(super) fn budget_predicates(preds: &mut Predictions, funcs: &[mir::Func]) -> FxHashSet<DeclId> {
    let mut budget = 16usize;
    let mut targets = FxHashSet::default();
    let mut counts = BTreeMap::<DeclId, usize>::new();
    let all = || preds.funcs.values().chain(preds.clones.iter().map(|c| &c.pred));
    for p in all() {
        for inst in p.insts.values() {
            if let IPred::GuardPredicate(d) = inst {
                counts.insert(*d, 1);
            }
        }
    }
    if counts.is_empty() {
        return targets;
    }
    for p in all().flat_map(|p| std::iter::once(p).chain(p.ctr_generic.as_deref())) {
        for inst in p.insts.values() {
            let d = match inst {
                IPred::GuardPredicate(d) | IPred::DirectGuard(d) | IPred::Direct(d) | IPred::DirectMaybe(d)
                | IPred::ProtoDirect(d) | IPred::ProtoCha(d) | IPred::ArrIter(d) => d,
                _ => continue,
            };
            if let Some(n) = counts.get_mut(d) {
                *n += 1;
            }
        }
    }
    // A named static call (potentially also in cloned MIR) should never
    // target an arrow. Conservatively decline if it does.
    for i in funcs.iter().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
        if let Op::CallDirect(d, _) = &i.op {
            counts.remove(d);
        }
    }
    for (d, n) in counts {
        if n <= budget && preds.funcs.get(&d).is_some_and(|p| p.hint.is_none() && p.rcon.is_none() && !p.dead_fn) {
            targets.insert(d);
            budget -= n;
        }
    }
    for p in preds.funcs.values_mut().chain(preds.clones.iter_mut().map(|c| &mut c.pred)) {
        let mut left = 2;
        p.insts.retain(|_, inst| {
            if let IPred::GuardPredicate(d) = inst {
                if left == 0 || !targets.contains(d) {
                    return false;
                }
                left -= 1;
                *inst = IPred::DirectGuard(*d);
                preds.stats.direct += 1;
            }
            true
        });
    }
    targets
}

/// IPred::DirectGuard (TSN_V2_CALLG=0: off)
pub(crate) fn callg_on() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| std::env::var("TSN_V2_CALLG").map_or(true, |v| v != "0"))
}

/// `rest_local` with `GetIterator` via stack `IterHere` (TSN_V2_REST_ITER=0: off)
pub(crate) fn rest_iter_on() -> bool {
    static R: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *R.get_or_init(|| std::env::var("TSN_V2_REST_ITER").map_or(true, |v| v != "0"))
}

/// Known-array modeling for `Prim::Append`/`AppendHole`/`AppendSpread`/`Apply` (TSN_V2_SPREAD_PRED=0: off)
fn spread_pred_on() -> bool {
    static S: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("TSN_V2_SPREAD_PRED").map_or(true, |v| v != "0"))
}

/// The one function whose closures (made in this function: MakeClosure) reach `v` through its block parameters, the
/// other incoming values being anything (an unknown callee joined with a local arrow function): IPred::DirectGuard
fn phi_closure(f: &mir::Func, v: ValId) -> Option<DeclId> {
    let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
    for b in &f.blocks {
        for i in &b.insts {
            def.insert(i.dst, &i.op);
        }
    }
    let mut work = vec![v];
    let mut seen: FxHashSet<ValId> = FxHashSet::default();
    let mut found: Option<DeclId> = None;
    let mut phis = 0;
    while let Some(x) = work.pop() {
        if !seen.insert(x) {
            continue;
        }
        if let Some(Op::MakeClosure(d, _)) = def.get(&x) {
            if found.is_some_and(|y| y != *d) {
                return None;
            }
            found = Some(*d);
            continue;
        }
        // a block parameter: the values its predecessors pass
        for (bi, b) in f.blocks.iter().enumerate() {
            let Some(j) = b.params.iter().position(|&p| p == x) else { continue };
            phis += 1;
            if phis > 8 {
                return None;
            }
            for p in &f.blocks {
                let mut take = |t: &mir::BlockId, a: &Vec<ValId>| {
                    if *t as usize == bi && let Some(&y) = a.get(j) {
                        work.push(y);
                    }
                };
                match &p.term {
                    mir::Term::Jump(t, a) => take(t, a),
                    mir::Term::Branch(_, t, a, e, b2) => {
                        take(t, a);
                        take(e, b2);
                    }
                    _ => {}
                }
            }
        }
    }
    found
}
