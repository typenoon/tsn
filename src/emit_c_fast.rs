//! Fast loops (docs/REPORT-v2opt.md "Fast loops"): a second copy of a loop in which every operation is its fast path
//! and every slow path (an index out of range, a hole, another hidden class, a full array) is a jump into the ordinary copy,
//! to the point just before the operation. LIR values are C locals shared by both copies, so a jump needs no state transfer.
//!
//! What the copy is for: with no call and no exception check in the loop, gcc keeps the loop's doubles in registers, and what
//! does not change in the copy is computed once, before it ("the entry", label `p<h>`: every jump to the loop's header goes
//! there, also the ordinary copy's back edge, so one slow iteration does not lose the rest of the loop):
//! - the length and element buffer of an array that is the same on every iteration (nothing in the copy can shrink or move
//!   an array: growing one is a slow path);
//! - "every element is a number" for arrays read as numbers (tsn2_arr_allnum; the copy stores only numbers then);
//! - the index range: for an induction variable i (every back edge passes i + c, c >= 0) and accesses a[i + k] on every
//!   iteration, one comparison with the least `length - k` at the header replaces the bounds checks. When the header's
//!   own test is `i < n` with n unchanged, n joins the limit and the test goes too. Past the limit the ordinary copy goes on.
//!
//! The copy is made of the blocks of the loop that have only such operations (`Cls`); an edge to any other block leaves it.
//! A pure function of the LIR function (the unit cache key needs nothing new). Switch: `TSN_V2_FAST=0` (A/B runs only).
use super::super::lir_opt::OOp;
use super::*;
use rustc_hash::{FxHashMap, FxHashSet};

#[path = "emit_c_fast_bits.rs"]
mod bits;

/// gcc allocates registers per loop: a double that lives across the calls of a loop's ordinary copy otherwise stays in memory in
/// the fast copy too (no xmm register survives a call), a store and a load per turn (bench/alloc: 329 ms against 256). In the C
/// itself, so that every way of building has it; after the runtime's headers.
pub const PRAGMA: &str = if cfg!(target_os = "macos") { "" } else { "#pragma GCC optimize(\"ira-region=all\", \"tree-loop-vectorize\")\n\n" };

#[derive(Default)]
pub struct Plan {
    /// headers of the loops with a fast copy
    headers: FxHashSet<u32>,
    /// the points of the ordinary copy that the fast one jumps to: (block, instruction)
    side: FxHashSet<(u32, usize)>,
    /// On an ordinary back edge, test the updated counter before re-entering.
    last: FxHashMap<u32, String>,
    /// C declarations (function scope) and the copies' text
    pub decls: String,
    pub entry: String,
    pub text: String,
    /// The checked copy eliminates a general remainder on every turn.
    pub reduces_remainder: bool,
}

fn use_counts(f: &LFunc) -> Vec<usize> {
    let mut counts = vec![0; f.tys.len()];
    for v in exc::reads(f) {
        counts[v as usize] += 1;
    }
    counts
}

/// Collect once, only if the function contains a candidate pair.
pub(super) struct CopyUses {
    counts: Vec<usize>,
    fields: FxHashMap<LVal, Root>,
}

impl CopyUses {
    fn new(f: &LFunc) -> Self {
        let mut fields = FxHashMap::default();
        for block in &f.blocks {
            for pair in block.insts.windows(2) {
                if let LOp::Opt(OOp::InstGet { proven: true, o, slot, k, .. }) = pair[1].op
                    && k != u32::MAX && pair[0].dst == o && matches!(pair[0].op, LOp::This)
                {
                    fields.insert(pair[1].dst, Root::ThisField { slot, key: k });
                }
            }
        }
        Self { counts: use_counts(f), fields }
    }

    // A profitability filter only. Even two reads of the same field can
    // return different views, so the generated code still tests identity.
    fn same_source(&self, src: LVal, dst: LVal) -> bool {
        src == dst || self.fields.get(&src).is_some_and(|s| Some(s) == self.fields.get(&dst))
    }
}

impl Plan {
    /// the C label of block `t` as a jump target
    pub fn lab(&self, t: u32) -> String {
        if self.headers.contains(&t) { format!("p{t}") } else { format!("b{t}") }
    }
    /// After parallel copies. A true comparison merely routes to the
    /// ordinary header, keeping its instructions and both edges intact.
    pub fn backedge(&self, b: u32) -> &str {
        self.last.get(&b).map_or("", String::as_str)
    }
    /// Return whether this instruction is also a fallback from a fast copy.
    pub fn side(&self, o: &mut String, b: usize, i: usize) -> bool {
        let fallback = self.side.contains(&(b as u32, i));
        if fallback {
            let _ = writeln!(o, "s{b}_{i}:;");
        }
        fallback
    }

    /// Copy one integer element without a round trip through a boxed Number.
    /// Leave the original pair and both exception checks in place on every miss.
    pub(super) fn ta_copy(&self, o: &mut String, f: &LFunc, fr: &emit_gc::Frame, b: usize, j: usize, uses: &mut Option<CopyUses>) -> Option<LVal> {
        let insts = &f.blocks[b].insts;
        let get = &insts[j];
        let LOp::Opt(OOp::TaGet(src, k, ek @ 0..=6, 0)) = get.op else { return None };
        // The only intervening instruction allowed is a lossless widening
        // of the destination index. Use its already available input below.
        let next = insts.get(j + 1)?;
        let wide = match next.op {
            LOp::Opt(OOp::Conv(LTy::I32, LTy::I64, x)) if matches!(next.exc, LExc::None) => Some(x),
            _ => None,
        };
        let end = j + 1 + wide.is_some() as usize;
        let set = insts.get(end)?;
        let LOp::Opt(OOp::TaSet(dst, mut d, val, kind)) = set.op else { return None };
        if ek != kind || val != get.dst || (j..=end).any(|i| self.side.contains(&(b as u32, i))) {
            return None;
        }
        // Count uses on exception edges and terminators as well. No skipped
        // SSA definition may be needed after the copy.
        let info = uses.get_or_insert_with(|| CopyUses::new(f));
        if !info.same_source(src, dst) {
            return None;
        }
        let counts = &info.counts;
        if counts[val as usize] != 1 || counts[set.dst as usize] != 0 {
            return None;
        }
        if let Some(x) = wide {
            if d != next.dst || counts[d as usize] != 1 {
                return None;
            }
            d = x;
        }
        let index = |v, name: &str| {
            let key = fr.v(v);
            match f.tys[v as usize] {
                LTy::I32 | LTy::I64 => Some(format!("({name} = {key}, 1)")),
                LTy::F64 => Some(format!("tsn2p_index_of({key}, &{name})")),
                _ => None,
            }
        };
        let (read, write) = (index(k, "i_")?, index(d, "j_")?);
        let (a, z) = (fr.v(src), fr.v(dst));
        o.push_str("#ifndef TSN2_VERIFY\n  { int64_t i_, j_;\n");
        // Match ta_get_d / ta_get_i's order so a miss can share the read checks.
        let _ = writeln!(o, "    if (__builtin_expect({read} && tsn2p_is_ta({a}, {ek}) && (uint64_t)i_ < tsn2_ta({a})->len");
        let _ = writeln!(o, "        && !tsn2_pend && {a} == {z} && {write} && (uint64_t)j_ < tsn2_ta({a})->len, 1)) {{");
        let _ = writeln!(o, "      uint8_t *p_ = tsn2_ta_ptr(tsn2_ta({a}));");
        let _ = writeln!(o, "      tsn2p_tasti(p_, j_, {ek}, tsn2p_tali(p_, i_, {ek})); goto tc{};", set.dst);
        o.push_str("    }\n  }\n#endif\n");
        Some(set.dst)
    }
}

/// Plan before emission: a jump target need not follow its source in block order.
#[derive(Default)]
pub(super) struct StrPairs {
    pub before: FxHashMap<LVal, String>,
    pub after: FxHashSet<LVal>,
}

// (receiver, key, proven string). Accept a generic read only with a boxed double.
fn pair_elem(op: &LOp, fr: &emit_gc::Frame) -> Option<(LVal, LVal, bool)> {
    match op {
        LOp::GetElemV(o, k) if fr.boxed[*k as usize] => Some((*o, *k, false)),
        LOp::Opt(OOp::StrFn("tsn2p_strelem", LTy::V, o, args))
            if let [(LTy::F64, k)] = args.as_slice() => Some((*o, *k, true)),
        _ => None,
    }
}

impl Plan {
    pub(super) fn str_pairs(&self, f: &LFunc, fr: &emit_gc::Frame, cold: &cold::Cold) -> StrPairs {
        let mut pairs = StrPairs::default();
        if !f.blocks.iter().any(|b| b.insts.iter().any(|i| matches!(i.op, LOp::Opt(OOp::StrFn("tsn2p_strelem", ..))))) {
            return pairs;
        }
        let counts = use_counts(f);
        let mut incoming = vec![0usize; f.blocks.len()];
        for b in &f.blocks {
            for (t, _) in exc::succs(b) {
                incoming[t as usize] += 1;
            }
        }
        for (start, block) in f.blocks.iter().enumerate() {
            if !cold.hot(start) {
                continue;
            }
            for (at, left) in block.insts.iter().enumerate() {
                let Some((a, x, sa)) = pair_elem(&left.op, fr) else { continue };
                // At most one plain, single-entry jump per step. Check side exits
                // at terminators too. Never bypass a fast-loop re-entry.
                let (mut b, mut j) = (start, at);
                let mut next = || {
                    if self.side.contains(&(b as u32, j)) {
                        return None;
                    }
                    let block = &f.blocks[b];
                    if j == block.insts.len() {
                        let LTerm::Jump(t, args) = &block.term else { return None };
                        if !args.is_empty() || self.headers.contains(t) || self.last.contains_key(&(b as u32)) {
                            return None;
                        }
                        b = *t as usize;
                        j = 0;
                        if b == 0 || b == start || incoming[b] != 1 || !f.blocks[b].params.is_empty() || !cold.hot(b) || self.side.contains(&(*t, 0)) {
                            return None;
                        }
                    }
                    j += 1;
                    f.blocks[b].insts.get(j - 1)
                };
                let Some((dst, y, z, op)) = str_compare(&mut next, fr, &counts, sa) else { continue };
                let (a, z) = (fr.v(a), fr.v(z));
                let x = if sa { fr.v(x).to_string() } else { format!("tsn2_d({})", fr.v(x)) };
                // cu_fast cannot allocate. It bounds-checks the view, uses the offset
                // only on a live slice, and rejects unflattened concatenations. Its
                // charCodeAt semantics require a separate exact-integer check here.
                let mut code = String::from("#ifndef TSN2_VERIFY\n  { int64_t j_; int32_t l_, r_;\n");
                let _ = writeln!(code, "    if (__builtin_expect(!tsn2_pend && tsn2_isstr({a}) && tsn2_isstr({z})");
                let _ = writeln!(code, "        && tsn2p_index_of({x}, &j_) && tsn2p_index_of({y}, &j_)");
                let _ = writeln!(code, "        && (l_ = tsn2p_cu_fast({a}, {x})) >= 0 && (r_ = tsn2p_cu_fast({z}, {y})) >= 0, 1)) {{");
                let _ = writeln!(code, "      {} = l_ {op} r_; goto sp{dst};", fr.v(dst));
                code.push_str("    }\n  }\n#endif\n");
                pairs.before.insert(left.dst, code);
                pairs.after.insert(dst);
            }
        }
        pairs
    }
}

// Every skipped SSA definition must feed only this chain (including uses on
// exceptional edges and terminators). Thus the second receiver and index are
// available before the first read, modulo a literal and its optional boxing.
fn str_compare<'a>(next: &mut impl FnMut() -> Option<&'a LInst>, fr: &emit_gc::Frame, counts: &[usize], sa: bool) -> Option<(LVal, String, LVal, &'static str)> {
    let left = next()?;
    let mut right = next()?;
    let single = |i: &LInst| counts[i.dst as usize] == 1;
    let lit = if let LOp::ConstF64(n) = right.op {
        if !single(right) || !matches!(right.exc, LExc::None) { return None; }
        let v = right.dst;
        right = next()?;
        Some((v, n))
    } else { None };
    let boxed = if let LOp::BoxF64(k) = right.op {
        if !single(right) || !matches!(right.exc, LExc::None) { return None; }
        let v = right.dst;
        right = next()?;
        Some((v, k))
    } else { None };
    let (z, key, sz) = pair_elem(&right.op, fr)?;
    let cmp = next()?;
    let LOp::VCmp(op @ (BinOp::StrictEq | BinOp::StrictNe), x, y) = cmp.op else { return None };
    if !(sa || sz) || !single(left) || !single(right) || x != left.dst || y != right.dst || !matches!(cmp.exc, LExc::None) {
        return None;
    }
    let k = match boxed {
        Some((v, k)) if !sz && key == v => k,
        Some(_) => return None,
        None => key,
    };
    let index = match lit {
        Some((v, n)) if v == k => c_double(n),
        Some(_) => return None,
        None if sz || boxed.is_some() => fr.v(k).to_string(),
        None => format!("tsn2_d({})", fr.v(k)),
    };
    Some((cmp.dst, index, z, if op == BinOp::StrictEq { "==" } else { "!=" }))
}

/// What an operation is to a fast copy.
#[derive(Clone, Copy, PartialEq)]
enum Cls {
    /// emitted as in the ordinary copy: runs no JS code, cannot throw, changes no array's length or buffer
    Plain,
    /// has a fast form (`fast`)
    Fast,
    /// neither: its block is not copied
    Slow,
}

// (An exception edge does not matter here: it belongs to a MIR operation whose LIR operations are all Plain or Fast, and a
// Fast one that does not jump out has not thrown.)
fn cls(i: &LInst, strs: &Strings) -> Cls {
    use super::super::lir_opt::cannot_throw;
    use BinOp::*;
    match &i.op {
        LOp::Opt(o) => match o {
            OOp::ArrGet(..) | OOp::ArrGetD(..) | OOp::ArrGetShr(..) | OOp::ArrGetV(..) | OOp::ArrGetIN(..) | OOp::ArrGetDN(..) | OOp::ArrSet(..) | OOp::ArrSetD(..) | OOp::ArrSetV(..) | OOp::ArrPush(..) => Cls::Fast,
            OOp::TaGet(..) | OOp::TaSet(..) | OOp::DvGet { .. } => Cls::Fast,
            OOp::GetM(_, _, k) if matches!(strs.list[*k as usize].as_str(), "length" | "byteLength") => Cls::Fast,
            OOp::ToNumPrim(_) | OOp::TyChk(..) | OOp::GetGuard(..) | OOp::SetGuard(..) | OOp::StrCharCode(..) => Cls::Fast,
            OOp::InstGet { proven: false, .. } | OOp::InstSet { proven: false, .. } => Cls::Fast,
            OOp::CallM(_, _, k, args) if math_call(&strs.list[*k as usize], args.len()).is_some() => Cls::Fast,
            OOp::MethodChk(..) | OOp::Trap(..) => Cls::Slow,
            OOp::NewLit(..) | OOp::NewArrF(_) => Cls::Plain,
            _ if cannot_throw(&i.op) => Cls::Plain,
            _ => Cls::Slow,
        },
        LOp::ToNumV(_) | LOp::ToNumMixV(_) | LOp::VAdd(..) | LOp::VCmp(Lt | Le | Gt | Ge | LooseEq | LooseNe, ..) | LOp::GetElemV(..) | LOp::SetElemV(..) | LOp::GetIC(..) | LOp::SetIC(..) => Cls::Fast,
        LOp::Rt(n, _) if rt_num(n).is_some() => Cls::Fast,
        LOp::GlobalIC(..) => Cls::Fast,
        LOp::NewArr(_) | LOp::LoadMod(_) | LOp::StoreMod(..) | LOp::LoadCell(_) | LOp::StoreCell(..) | LOp::EnvCell(_) | LOp::EnvVal(_) | LOp::This | LOp::VIsNullish(_) | LOp::F64BitNot(_) | LOp::VCmp(StrictEq | StrictNe, ..) => Cls::Plain,
        op if cannot_throw(op) => Cls::Plain,
        _ => Cls::Slow,
    }
}

/// a generic operator on tagged values when its operands are numbers: the C expression of the double result
fn rt_num(n: &str) -> Option<&'static str> {
    Some(match n {
        "tsn2_sub_v" => "x_ - y_",
        "tsn2_mul_v" => "x_ * y_",
        "tsn2_div_v" => "x_ / y_",
        "tsn2_mod_v" => "tsn2p_fmod(x_, y_)",
        "tsn2_band_v" => "(double)(tsn2_toi32(x_) & tsn2_toi32(y_))",
        "tsn2_bor_v" => "(double)(tsn2_toi32(x_) | tsn2_toi32(y_))",
        "tsn2_bxor_v" => "(double)(tsn2_toi32(x_) ^ tsn2_toi32(y_))",
        "tsn2_shl_v" => "(double)(int32_t)((uint32_t)tsn2_toi32(x_) << (tsn2_toi32(y_) & 31))",
        "tsn2_shr_v" => "(double)(tsn2_toi32(x_) >> (tsn2_toi32(y_) & 31))",
        "tsn2_bitnot_v" => "(double)~tsn2_toi32(x_)",
        "tsn2_inc_v" => "x_ + 1",
        "tsn2_dec_v" => "x_ - 1",
        "tsn2_neg_v" => "-x_",
        "tsn2_tonumeric" => "x_",
        _ => return None,
    })
}

/// `Math.k(x)` / `Math.k(x, y)` through a method cache (OOp::CallM, whatever the solver knows): the built-in's native and
/// the C expression of the result of numbers x_, y_ (rt/tsn2_strfn.h TSN2_CALLM_MATH1 / 2)
fn math_call(k: &str, argc: usize) -> Option<(&'static str, &'static str)> {
    Some(match (k, argc) {
        ("min", 2) => ("tsn2_math_min", "tsn2p_fmin(x_, y_)"),
        ("max", 2) => ("tsn2_math_max", "tsn2p_fmax(x_, y_)"),
        ("floor", 1) => ("tsn2_math_floor", "tsn2p_floor(x_)"),
        ("ceil", 1) => ("tsn2_math_ceil", "tsn2p_ceil(x_)"),
        ("round", 1) => ("tsn2_math_round", "tsn2p_round(x_)"),
        ("abs", 1) => ("tsn2_math_abs", "fabs(x_)"),
        _ => return None,
    })
}

/// the array an access reads or writes, and its index
fn access(op: &LOp) -> Option<(LVal, LVal)> {
    match op {
        LOp::GetElemV(a, k) | LOp::SetElemV(a, k, _) => return Some((*a, *k)),
        LOp::Opt(OOp::ArrGet(a, k, _) | OOp::ArrGetD(a, k, _) | OOp::ArrGetShr(a, k) | OOp::ArrGetV(a, k, _) | OOp::ArrGetIN(a, k, _) | OOp::ArrGetDN(a, k, _)) => Some((*a, *k)),
        LOp::Opt(OOp::ArrSet(a, k, _, _) | OOp::ArrSetD(a, k, _, _) | OOp::ArrSetV(a, k, _, _) | OOp::TaGet(a, k, ..) | OOp::TaSet(a, k, ..) | OOp::DvGet { o: a, off: k, .. }) => Some((*a, *k)),
        _ => None,
    }
}
/// a `charCodeAt` read (StrCharCode) as (string, index), when its index may take an integer shadow (TSN_V2_STRCC_SHADOW=0: not)
fn strcc(op: &LOp) -> Option<(LVal, LVal)> {
    match op {
        LOp::Opt(OOp::StrCharCode(s, k)) if strcc_on() => Some((*s, *k)),
        _ => None,
    }
}
/// the string of an inline char-code read: a flattened rope (`s += x` in a loop, read after) is its flat string, through
/// tsn2p_s1v (rt/tsn2_opt.h); one-file programs only (pi, split: +448 B of .text for nothing measured there);
/// TSN_V2_FLATROPE=0: the value's own string (a flattened rope takes the generic read)
fn s1v() -> &'static str {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *C.get_or_init(|| {
        std::env::var_os("TSN_V2_SPLIT").is_none_or(|d| d.is_empty()) && std::env::var("TSN_V2_FLATROPE").map_or(true, |v| v != "0")
    });
    if on { "tsn2p_s1v" } else { "tsn2_s" }
}
/// the kind test and the unit read of an inline char-code read: one-byte flat strings only, or (one-file programs,
/// TSN_V2_STRCC_WIDE=0 off) two-byte ones too — a text with one unit past 0xFF (entities' `Café … ©`) took the generic
/// read at every character
fn strcc_wide() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| std::env::var_os("TSN_V2_SPLIT").is_none_or(|d| d.is_empty()) && std::env::var("TSN_V2_STRCC_WIDE").map_or(true, |v| v != "0"))
}
/// `c_` = the unit at j_ of s_ (both declared by the caller), else `goto lab`; `ix` gives j_: `j_ = <int>;` already done
/// (None) or the double to convert (Some).
fn cc_read(ix: Option<&str>, lab: &str, lookup: bool) -> String {
    let pre = ix.map_or(String::new(), |k| format!("j_ = tsn2p_trunc_idx({k}); "));
    if lookup && strcc_wide() {
        // Check the view's length even for append buffers. A live slice points straight to a flat string.
        // Flattening (including at GC) clears the right pointer but can leave the old offset in pad2.
        format!("{pre}if (__builtin_expect((uint64_t)j_ >= s_->len, 0)) goto {lab}; \
            if (__builtin_expect(s_->kind == TSN2_SROPE, 0)) {{ \
            if (s_->pad != TSN2_SLICE || !tsn2_ropep(s_)[1]) goto {lab}; \
            j_ += s_->pad2; s_ = tsn2_ropep(s_)[0]; }} c_ = tsn2_cu(s_, (uint32_t)j_);")
    } else if strcc_wide() {
        format!("{pre}if (__builtin_expect((uint64_t)j_ >= s_->len, 0)) goto {lab}; if (__builtin_expect(s_->kind == TSN2_S1, 1)) c_ = (unsigned char)s_->b[j_]; else if (s_->kind == TSN2_S2) c_ = tsn2_s2p(s_)[j_]; else goto {lab};")
    } else {
        format!("{pre}if (__builtin_expect(s_->kind != TSN2_S1 || (uint64_t)j_ >= s_->len, 0)) goto {lab}; c_ = (unsigned char)s_->b[j_];")
    }
}
fn strcc_on() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| std::env::var("TSN_V2_STRCC_SHADOW").map_or(true, |v| v != "0"))
}
/// the access tests that it has an array (a typed array)
fn checked(op: &LOp) -> bool {
    matches!(op, LOp::GetElemV(..) | LOp::SetElemV(..) | LOp::Opt(OOp::TaGet(..) | OOp::TaSet(..) | OOp::DvGet { .. } | OOp::ArrGet(_, _, true) | OOp::ArrGetD(_, _, true) | OOp::ArrGetV(_, _, true) | OOp::ArrGetIN(_, _, true) | OOp::ArrGetDN(_, _, true) | OOp::ArrSet(_, _, _, true) | OOp::ArrSetD(_, _, _, true) | OOp::ArrSetV(_, _, _, true)))
}
/// the value an access stores
fn stored(op: &LOp) -> Option<LVal> {
    match op {
        LOp::SetElemV(_, _, v) | LOp::Opt(OOp::ArrSet(_, _, v, _) | OOp::ArrSetD(_, _, v, _) | OOp::ArrSetV(_, _, v, _) | OOp::TaSet(_, _, v, _)) => Some(*v),
        _ => None,
    }
}

fn succ(t: &LTerm) -> Vec<(u32, &Vec<LVal>)> {
    match t {
        LTerm::Jump(t, a) => vec![(*t, a)],
        LTerm::Branch(_, t, a, e, b) => vec![(*t, a), (*e, b)],
        _ => vec![],
    }
}

/// A value inside the copy that does not change from one iteration to the next, by where it can be read at the entry.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Root {
    Val(LVal),
    Mod(DeclId),
    Local(u32),
    This,
    ThisField { slot: u32, key: u32 },
    /// what a cell holds: one captured (its place in the environment), one made before the loop
    Env(u32),
    Cell(LVal),
}

struct Loop<'a> {
    f: &'a LFunc,
    h: u32,
    /// the suffix of the copy's names
    tag: String,
    /// the headers of the loops inside the copy
    inner: FxHashSet<u32>,
    /// the copied blocks, the header first
    set: Vec<u32>,
    /// copied blocks on every way from the header to a back edge
    always: FxHashSet<u32>,
    /// values defined by instructions / parameters of the copied blocks
    defs: FxHashMap<LVal, &'a LOp>,
    params: FxHashSet<LVal>,
    /// parameter of a copied block → the value it always equals (a header parameter: itself)
    alias: FxHashMap<LVal, LVal>,
    /// header parameters every back edge passes unchanged
    inv: FxHashSet<LVal>,
    mods_stored: FxHashSet<DeclId>,
    locals_stored: FxHashSet<u32>,
    pushes: bool,
    stores_cells: bool,
    /// Only the integer copy of a complete innermost loop (see `can_hoist_fields`).
    hoist_fields: bool,
    /// what the copy stores into arrays: (array, value)
    stores: Vec<(LVal, LVal)>,
    /// reads of `length` (GetM) → the array they read, in the order of `arrays()`: its length local
    lens: FxHashMap<LVal, usize>,
}

const MAX_INSTS: usize = 1200;

/// The loops worth a fast copy: innermost natural loops with an array / slot fast path on a way round the loop.
fn find<'a>(f: &'a LFunc, strs: &Strings) -> Vec<Loop<'a>> {
    let n = f.blocks.len();
    let mut preds: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut exc_target = vec![false; n];
    for (bi, b) in f.blocks.iter().enumerate() {
        let mut add = |t: u32| {
            if !preds[t as usize].contains(&(bi as u32)) {
                preds[t as usize].push(bi as u32)
            }
        };
        succ(&b.term).iter().for_each(|(t, _)| add(*t));
        let mut exc = |e: &LExc| {
            if let LExc::To(h, _) = e {
                add(*h);
                exc_target[*h as usize] = true;
            }
        };
        b.insts.iter().for_each(|i| exc(&i.exc));
        if let LTerm::Throw(_, e, _) = &b.term {
            exc(e);
        }
    }
    // reverse postorder, immediate dominators (Cooper, Harvey, Kennedy)
    let mut order = Vec::new();
    let mut seen = vec![false; n];
    let all_succ = |b: usize| -> Vec<u32> {
        let mut v: Vec<u32> = succ(&f.blocks[b].term).iter().map(|x| x.0).collect();
        v.extend(f.blocks[b].insts.iter().filter_map(|i| if let LExc::To(h, _) = &i.exc { Some(*h) } else { None }));
        if let LTerm::Throw(_, LExc::To(h, _), _) = &f.blocks[b].term {
            v.push(*h);
        }
        v
    };
    let mut stack = vec![(0usize, all_succ(0), 0usize)];
    seen[0] = true;
    while let Some((b, ss, k)) = stack.last_mut() {
        if *k < ss.len() {
            let t = ss[*k] as usize;
            *k += 1;
            if !seen[t] {
                seen[t] = true;
                stack.push((t, all_succ(t), 0));
            }
        } else {
            order.push(*b);
            stack.pop();
        }
    }
    order.reverse();
    let mut num = vec![usize::MAX; n];
    order.iter().enumerate().for_each(|(i, &b)| num[b] = i);
    let mut idom = vec![usize::MAX; n];
    idom[0] = 0;
    let meet = |idom: &[usize], mut a: usize, mut b: usize| {
        while a != b {
            while num[a] > num[b] {
                a = idom[a];
            }
            while num[b] > num[a] {
                b = idom[b];
            }
        }
        a
    };
    loop {
        let mut changed = false;
        for &b in order.iter().skip(1) {
            let mut d = usize::MAX;
            for &p in &preds[b] {
                let p = p as usize;
                if idom[p] != usize::MAX {
                    d = if d == usize::MAX { p } else { meet(&idom, p, d) };
                }
            }
            if idom[b] != d {
                idom[b] = d;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let dom = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        if b == 0 || idom[b] == usize::MAX {
            return false;
        }
        b = idom[b];
    };
    // natural loops by header
    let mut bodies: std::collections::BTreeMap<u32, FxHashSet<u32>> = Default::default();
    for &b in &order {
        for t in all_succ(b) {
            if dom(t as usize, b) {
                let body = bodies.entry(t).or_default();
                body.insert(t);
                let mut work = vec![b as u32];
                while let Some(x) = work.pop() {
                    if body.insert(x) {
                        work.extend(preds[x as usize].iter().copied().filter(|p| seen[*p as usize]));
                    }
                }
            }
        }
    }
    let headers: FxHashSet<u32> = bodies.keys().copied().collect();
    let inner = |h: &u32, body: &FxHashSet<u32>| !headers.iter().any(|x| x != h && body.contains(x));
    let can = |h: &u32| !exc_target[*h as usize] && *h != 0;
    let mut loops: Vec<Loop> = bodies.iter().filter(|(h, body)| inner(h, body) && can(h)).filter_map(|(h, body)| Loop::new(f, *h, body, &headers, strs)).collect();
    // Build nests from the inside out. A middle loop may keep an array in locals
    // that the outer loop replaces each turn. In that case leave the middle loop
    // its own entry, just as for an innermost loop with a tighter index bound.
    let mut outer: Vec<(&u32, &FxHashSet<u32>)> = bodies.iter().filter(|(h, body)| !inner(h, body) && can(h)).collect();
    outer.sort_by_key(|(h, body)| (body.len(), std::cmp::Reverse(**h)));
    let mut nests: Vec<Loop> = Vec::new();
    for (h, body) in outer {
        let mut b = body.clone();
        let Some(all) = Loop::new(f, *h, body, &headers, strs) else { continue };
        for l in loops.iter().chain(&nests).filter(|l| body.contains(&l.h)) {
            let blocks = || l.set.iter().flat_map(|&b| &f.blocks[b as usize].insts);
            if l.range(&l.arrays(&[])).is_some() || blocks().filter_map(|i| access(&i.op)).any(|(a, _)| l.root(a).is_some() && all.root(a).is_none()) {
                bodies[&l.h].iter().for_each(|x| {
                    b.remove(x);
                });
            }
        }
        if b.contains(h)
            && let Some(l) = Loop::new(f, *h, &b, &headers, strs)
        {
            // The ordinary copy still needs the innermost entries. Avoid
            // duplicating middle loops already covered by this fast copy.
            nests.retain(|child| !l.set.contains(&child.h));
            nests.push(l);
        }
    }
    // Keep speculative field roots out of nest selection. A path excluded from
    // a partial copy could replace the field, run user code, or detach a buffer.
    for l in &mut loops {
        l.hoist_fields = bodies[&l.h].len() == l.set.len() && l.can_hoist_fields();
    }
    loops.extend(nests.into_iter().rev());
    loops
}

impl<'a> Loop<'a> {
    fn new(f: &'a LFunc, h: u32, body: &FxHashSet<u32>, headers: &FxHashSet<u32>, strs: &Strings) -> Option<Loop<'a>> {
        let ok = |b: u32| f.blocks[b as usize].insts.iter().all(|i| cls(i, strs) != Cls::Slow) && matches!(f.blocks[b as usize].term, LTerm::Jump(..) | LTerm::Branch(..));
        if std::env::var_os("TSN_V2_FAST_DEBUG").is_some() {
            for &b in body.iter() {
                for i in f.blocks[b as usize].insts.iter().filter(|i| cls(i, strs) == Cls::Slow) {
                    eprintln!("fast loops: {} ({:016x}) loop {h} of {} blocks, block {b}: {:?}", f.name, f.id.0, body.len(), i.op);
                }
            }
        }
        if !ok(h) {
            return None;
        }
        let mut set = vec![h];
        let mut k = 0;
        while k < set.len() {
            for (t, _) in succ(&f.blocks[set[k] as usize].term) {
                if body.contains(&t) && !set.contains(&t) && ok(t) {
                    set.push(t);
                }
            }
            k += 1;
        }
        // only the blocks from which a back edge is reached inside the copy
        loop {
            let keep: Vec<u32> = set.iter().copied().filter(|&b| succ(&f.blocks[b as usize].term).iter().any(|(t, _)| *t == h || (*t != b && set.contains(t)))).collect();
            if keep.len() == set.len() {
                break;
            }
            set = keep;
        }
        if set.first() != Some(&h) || !set.iter().any(|&b| succ(&f.blocks[b as usize].term).iter().any(|(t, _)| *t == h)) {
            return None;
        }
        let insts: Vec<&LInst> = set.iter().flat_map(|&b| f.blocks[b as usize].insts.iter()).collect();
        if insts.len() > MAX_INSTS || !insts.iter().any(|i| cls(i, strs) == Cls::Fast && !matches!(i.op, LOp::Opt(OOp::ArrPush(..)))) {
            return None;
        }
        let inner = set.iter().copied().filter(|b| *b != h && headers.contains(b)).collect();
        let mut l = Loop { f, h, tag: h.to_string(), inner, always: FxHashSet::default(), defs: insts.iter().map(|i| (i.dst, &i.op)).collect(), params: set.iter().flat_map(|&b| f.blocks[b as usize].params.iter().copied()).collect(), set, alias: Default::default(), inv: Default::default(), mods_stored: Default::default(), locals_stored: Default::default(), pushes: false, stores_cells: false, hoist_fields: false, stores: Vec::new(), lens: Default::default() };
        for i in insts {
            match &i.op {
                LOp::StoreMod(d, _) => {
                    l.mods_stored.insert(*d);
                }
                LOp::StoreCell(..) => l.stores_cells = true,
                LOp::Opt(OOp::LocalSet(n, _)) => {
                    l.locals_stored.insert(*n);
                }
                LOp::Opt(OOp::ArrPush(a, v)) => {
                    l.pushes = true;
                    l.stores.push((*a, *v));
                }
                op => l.stores.extend(stored(op).map(|v| (access(op).unwrap().0, v))),
            }
        }
        // blocks on every way round: those whose removal leaves no way from the header to a back edge
        for &b in &l.set {
            let mut seen: FxHashSet<u32> = FxHashSet::default();
            let mut work = if b == h { vec![] } else { vec![h] };
            let mut back = false;
            while let Some(x) = work.pop() {
                if !seen.insert(x) {
                    continue;
                }
                for (t, _) in succ(&f.blocks[x as usize].term) {
                    back |= t == h;
                    if t != h && t != b && l.set.contains(&t) {
                        work.push(t);
                    }
                }
            }
            if !back {
                l.always.insert(b);
            }
        }
        l.aliases();
        Some(l)
    }

    /// Only direct `this.key` loads whose slot and element kind agree at every
    /// use. Neither an invariant parameter nor a propagated alias proves this.
    /// No calls (including raw templates), allocation or named writes. Tagged
    /// numeric conversions and comparisons must have number-only fast paths
    /// that exit *before* coercion. Element stores may alias any other view:
    /// we cache only the view metadata and keep all loads/stores in LIR order.
    fn can_hoist_fields(&self) -> bool {
        if !self.defs.values().any(|op| matches!(op, LOp::Opt(OOp::InstGet { proven: true, .. }))) {
            return false;
        }
        let f = self.f;
        if f.blocks[self.h as usize].params.iter().any(|&v| matches!(f.tys[v as usize], LTy::V | LTy::Cell)) {
            return false;
        }
        let mut kinds = FxHashMap::default();
        let mut used = FxHashSet::default();
        let mut loads = 0;
        let mut shadows = None;
        for i in self.set.iter().flat_map(|&b| &f.blocks[b as usize].insts) {
            if matches!(i.exc, LExc::To(..)) {
                return false;
            }
            match &i.op {
                LOp::This | LOp::ConstF64(_) | LOp::F64Cmp(..) | LOp::F64Bin(BinOp::Add | BinOp::Sub, ..)
                | LOp::BoxF64(_) | LOp::ToNumV(_) | LOp::ToNumMixV(_)
                | LOp::VCmp(BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, ..)
                | LOp::Opt(OOp::ConstI32(_) | OOp::Conv(..) | OOp::Unbox(LTy::F64, _)
                    | OOp::IntBin(..) | OOp::IntCmp(..) | OOp::BitBin(..)
                    | OOp::ToI32(LTy::I32 | LTy::I64 | LTy::F64, _) | OOp::ToNumPrim(_)) => {}
                LOp::Opt(OOp::InstGet { proven: true, o, k, .. })
                    if *k != u32::MAX && matches!(self.defs.get(o), Some(LOp::This)) => loads += 1,
                // Exclude TaI32 (2): a Uint32 element after ToInt32 can be negative.
                LOp::Opt(OOp::TaGet(a, index, ek, 0 | 1 | 3) | OOp::TaSet(a, index, _, ek))
                    if *ek <= 6 => {
                    // Admit a double header index only with an integer shadow
                    // independent of field specialization. The copy keeps its
                    // exact entry guard and restores the double on side exits.
                    match f.tys[*index as usize] {
                        LTy::I64 => {}
                        LTy::F64 if f.blocks[self.h as usize].params.contains(index)
                            && shadows.get_or_insert_with(|| self.shadows(&[], &Default::default())).contains(index) => {}
                        _ => return false,
                    }
                    let Some(LOp::Opt(OOp::InstGet { slot, k, .. })) = self.defs.get(a) else { return false };
                    if kinds.insert(*slot, (*k, *ek)).is_some_and(|prev| prev != (*k, *ek)) {
                        return false;
                    }
                    used.insert(*a);
                }
                _ => return false,
            }
        }
        loads > 0 && loads == used.len()
    }

    /// a tagged value that is a number (boxed from a double)
    fn is_num(&self, v: LVal) -> bool {
        self.f.tys[v as usize] == LTy::F64 || matches!(self.defs.get(&v), Some(LOp::BoxF64(_)))
    }

    /// a tagged value that points nowhere (no barrier): a boolean, undefined, null
    fn is_imm(&self, v: LVal) -> bool {
        matches!(self.defs.get(&v), Some(LOp::BoxBool(_) | LOp::ConstUndef | LOp::ConstNull))
    }

    /// Optimistic copy propagation over the copy's block parameters, then the header parameters that never change.
    fn aliases(&mut self) {
        let f = self.f;
        let hp = &f.blocks[self.h as usize].params;
        let mut al: FxHashMap<LVal, Option<LVal>> = self.params.iter().map(|&p| (p, None)).collect(); // None: not seen yet
        hp.iter().for_each(|p| {
            al.insert(*p, Some(*p));
        });
        fn root(al: &FxHashMap<LVal, Option<LVal>>, v: LVal) -> Option<LVal> {
            al.get(&v).copied().unwrap_or(Some(v))
        }
        loop {
            let mut changed = false;
            for &b in &self.set {
                for (t, args) in succ(&f.blocks[b as usize].term) {
                    if t == self.h || !self.set.contains(&t) {
                        continue;
                    }
                    for (p, a) in f.blocks[t as usize].params.iter().zip(args) {
                        let Some(x) = root(&al, *a) else { continue };
                        let new = match al[p] {
                            None => x,
                            Some(y) if y == x => continue,
                            Some(y) if y == *p => continue,
                            Some(_) => *p, // two different values: itself
                        };
                        al.insert(*p, Some(new));
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        self.alias = al.into_iter().map(|(p, v)| (p, v.unwrap_or(p))).collect();
        let back: Vec<&Vec<LVal>> = self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)).filter(|(t, _)| *t == self.h).map(|(_, a)| a).collect();
        for (k, p) in hp.iter().enumerate() {
            if back.iter().all(|a| self.canon(a[k]) == *p) {
                self.inv.insert(*p);
            }
        }
    }

    fn canon(&self, v: LVal) -> LVal {
        self.alias.get(&v).copied().unwrap_or(v)
    }

    /// the value's unchanging source, readable at the entry
    /// `v` is (the same in every turn and) an array this function makes empty (`[]`, LOp::NewArr of nothing)
    fn made_arr(&self, v: LVal) -> bool {
        let Some(Root::Val(r)) = self.root(v) else { return false };
        self.f.blocks.iter().flat_map(|b| &b.insts).any(|i| i.dst == r && matches!(&i.op, LOp::NewArr(xs) if xs.is_empty()))
    }
    /// a loop-invariant load of a module global, cell, or local inside the copy
    pub fn inv_load(&self, v: LVal) -> bool {
        matches!(self.defs.get(&v), Some(LOp::LoadMod(_) | LOp::LoadCell(_) | LOp::Opt(OOp::LocalGet(_)))) && self.root(v).is_some()
    }
    fn root(&self, v: LVal) -> Option<Root> {
        if self.hoist_fields && let Some(LOp::Opt(OOp::InstGet { slot, k, .. })) = self.defs.get(&v) {
            return Some(Root::ThisField { slot: *slot, key: *k });
        }
        let v = self.canon(v);
        if self.inv.contains(&v) {
            return Some(Root::Val(v));
        }
        if self.params.contains(&v) {
            return None;
        }
        match self.defs.get(&v) {
            None => Some(Root::Val(v)), // defined outside the copy
            Some(LOp::LoadMod(d)) if !self.mods_stored.contains(d) => Some(Root::Mod(*d)),
            Some(LOp::This) => Some(Root::This),
            Some(LOp::LoadCell(c)) if !self.stores_cells => match self.defs.get(c) {
                Some(LOp::EnvCell(n)) => Some(Root::Env(*n)),
                None if !self.params.contains(c) => Some(Root::Cell(*c)),
                _ => None,
            },
            Some(LOp::Opt(OOp::LocalGet(n))) if !self.locals_stored.contains(n) => Some(Root::Local(*n)),
            _ => None,
        }
    }

    fn konst(&self, v: LVal) -> Option<i64> {
        match self.defs.get(&self.canon(v))? {
            LOp::ConstF64(x) if *x == x.trunc() && x.abs() < 1e9 => Some(*x as i64),
            LOp::Opt(OOp::Conv(_, LTy::I32 | LTy::I64, a)) => self.konst(*a),
            _ => None,
        }
    }

    /// an integer value as (value, constant offset), looking through conversions and constant additions inside the copy
    fn lin(&self, v: LVal) -> (LVal, i64) {
        let v = self.canon(v);
        match self.defs.get(&v) {
            Some(LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, LTy::I32 | LTy::I64, a))) => self.lin(*a),
            Some(LOp::Opt(OOp::IntBin(BinOp::Add, a, b))) => match (self.konst(*a), self.konst(*b)) {
                (_, Some(k)) => {
                    let (r, o) = self.lin(*a);
                    (r, o + k)
                }
                (Some(k), None) => {
                    let (r, o) = self.lin(*b);
                    (r, o + k)
                }
                _ => (v, 0),
            },
            Some(LOp::Opt(OOp::IntBin(BinOp::Sub, a, b))) => match self.konst(*b) {
                Some(k) => {
                    let (r, o) = self.lin(*a);
                    (r, o - k)
                }
                None => (v, 0),
            },
            _ => (v, 0),
        }
    }

    /// Tagged values used as numbers (through ToNumber, as an index; `more`), and the parameters they come through.
    fn num_uses(&self, more: &[LVal]) -> FxHashSet<LVal> {
        let f = self.f;
        let mut u: FxHashSet<LVal> = more.iter().map(|v| self.canon(*v)).collect();
        for i in self.set.iter().flat_map(|&b| &f.blocks[b as usize].insts) {
            if let LOp::Opt(OOp::ToNumPrim(a)) = &i.op {
                u.insert(self.canon(*a));
            }
            if let Some((_, k)) = access(&i.op)
                && f.tys[k as usize] == LTy::V
            {
                u.insert(self.canon(k));
            }
        }
        loop {
            let n = u.len();
            for (t, args) in self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)) {
                if self.set.contains(&t) {
                    for (p, a) in f.blocks[t as usize].params.iter().zip(args) {
                        if u.contains(p) {
                            u.insert(self.canon(*a));
                        }
                    }
                }
            }
            if u.len() == n {
                break;
            }
        }
        u.retain(|v| f.tys[*v as usize] == LTy::V);
        u
    }

    /// The tagged values of the copy that are numbers: boxed doubles, elements of arrays of numbers (`Arr::num`), and the
    /// parameters that get only such values (a header's: those used as numbers; the entry tests them).
    fn numbers(&self, arrs: &[Arr], num_use: &FxHashSet<LVal>) -> FxHashSet<LVal> {
        let f = self.f;
        let hp = &f.blocks[self.h as usize].params;
        let mut s: FxHashSet<LVal> = self.params.iter().copied().filter(|p| f.tys[*p as usize] == LTy::V && self.canon(*p) == *p && (!hp.contains(p) || num_use.contains(p))).collect();
        for (d, op) in &self.defs {
            let el = stored(op).is_none() && f.tys[*d as usize] == LTy::V && access(op).is_some_and(|(a, _)| self.root(a).is_some_and(|r| arrs.iter().any(|x| x.num && x.root == r)));
            // (the copy goes on past an addition, a `length`, an element of a typed array only when it is a number)
            let num = match op {
                LOp::BoxF64(_) | LOp::VAdd(..) => true,
                LOp::Rt(n, _) => rt_num(n).is_some(),
                LOp::Opt(OOp::GetM(..) | OOp::TaGet(..) | OOp::DvGet { .. }) => f.tys[*d as usize] == LTy::V,
                _ => false,
            };
            if el || num {
                s.insert(*d);
            }
        }
        loop {
            let mut gone: Vec<LVal> = Vec::new();
            for (t, args) in self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)) {
                if self.set.contains(&t) {
                    gone.extend(f.blocks[t as usize].params.iter().zip(args).filter(|(p, a)| s.contains(p) && !s.contains(&self.canon(**a))).map(|(p, _)| *p));
                }
            }
            if gone.is_empty() {
                break;
            }
            gone.iter().for_each(|p| {
                s.remove(p);
            });
        }
        s
    }

    /// Integer shadows: the doubles (and tagged numbers) that are array indices, with what they are computed from — counters
    /// moved by constants, elements of arrays of numbers — as an `int64_t J<h>_<v>` next to the double, so that an access
    /// needs no conversion. The entry checks that those it starts from are integers (|j| < 2^51, again at the header:
    /// within one turn constants cannot take one to 2^53, so the sums are exact); a shadow is only compared and indexed with.
    fn shadows(&self, arrs: &[Arr], tagged: &FxHashSet<LVal>) -> FxHashSet<LVal> {
        let f = self.f;
        let insts = || self.set.iter().flat_map(|&b| &f.blocks[b as usize].insts);
        let ok_ty = |v: LVal| f.tys[v as usize] == LTy::F64 || (f.tys[v as usize] == LTy::V && (tagged.contains(&v) || self.inv.contains(&v)));
        // the values a shadow is computed from; None: not from integers
        let from = |v: LVal| -> Option<Vec<LVal>> {
            if !ok_ty(v) {
                return None;
            }
            if self.params.contains(&v) {
                if self.inv.contains(&v) {
                    return Some(vec![]);
                }
                let mut out = Vec::new();
                for (t, args) in self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)) {
                    if self.set.contains(&t) {
                        out.extend(f.blocks[t as usize].params.iter().zip(args).filter(|(p, _)| **p == v).map(|(_, a)| self.canon(*a)));
                    }
                }
                return Some(out);
            }
            match self.defs.get(&v) {
                None => (f.tys[v as usize] == LTy::F64).then(Vec::new),
                Some(op) => match op {
                    LOp::F64Bin(BinOp::Add, a, b) | LOp::F64Bin(BinOp::Sub, a, b) => match (self.int_const(*a), self.int_const(*b)) {
                        (None, Some(_)) => Some(vec![self.canon(*a)]),
                        (Some(_), None) if matches!(op, LOp::F64Bin(BinOp::Add, ..)) => Some(vec![self.canon(*b)]),
                        _ => None,
                    },
                    LOp::BoxF64(a) => Some(vec![self.canon(*a)]),
                    // a char code (a unit of a flat string, 0..65535): its integer is made where it is read
                    LOp::Opt(OOp::StrCharCode(..)) if strcc_on() => Some(vec![]),
                    LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a)) if tagged.contains(&self.canon(*a)) => Some(vec![self.canon(*a)]),
                    op if stored(op).is_none() && access(op).is_some_and(|(a, _)| self.root(a).is_some_and(|r| arrs.iter().any(|x| x.num && x.root == r))) => Some(vec![]),
                    _ => None,
                },
            }
        };
        let leaf = |v: LVal| self.jleaf(v).is_some();
        // candidates: everything the indices come from, plus StrCharCode results compared against integers
        // (so `const c = s.charCodeAt(i); if (c === 60 || c === 38) ...` stays purely integer with no double conversions)
        let mut index: Vec<LVal> = insts().filter_map(|i| access(&i.op).or_else(|| strcc(&i.op))).map(|x| self.canon(x.1)).filter(|k| !matches!(f.tys[*k as usize], LTy::I32 | LTy::I64)).collect();
        for i in insts() {
            if strcc(&i.op).is_some() {
                let d = i.dst;
                let cmp_int = insts().any(|u| match &u.op {
                    LOp::F64Cmp(_, a, b) => (*a == d && (self.int_const(*b).is_some() || self.jleaf(*b).is_some()))
                        || (*b == d && (self.int_const(*a).is_some() || self.jleaf(*a).is_some())),
                    _ => false,
                });
                if cmp_int {
                    index.push(d);
                }
            }
        }
        let mut s: FxHashMap<LVal, Vec<LVal>> = FxHashMap::default();
        let mut work: Vec<LVal> = index.iter().copied().filter(|v| !leaf(*v)).collect();
        while let Some(v) = work.pop() {
            if s.contains_key(&v) {
                continue;
            }
            if let Some(x) = from(v) {
                work.extend(x.iter().copied().filter(|v| !leaf(*v)));
                s.insert(v, x);
            }
        }
        loop {
            let gone: Vec<LVal> = s.iter().filter(|(_, x)| x.iter().any(|a| !leaf(*a) && !s.contains_key(a))).map(|(v, _)| *v).collect();
            if gone.is_empty() {
                break;
            }
            gone.iter().for_each(|v| {
                s.remove(v);
            });
        }
        // what the remaining indices need
        let mut out: FxHashSet<LVal> = FxHashSet::default();
        let mut work: Vec<LVal> = index.into_iter().filter(|v| s.contains_key(v)).collect();
        // (an element read as an index once is converted there)
        work.retain(|v| !(self.defs.get(v).is_some_and(|op| access(op).is_some())));
        while let Some(v) = work.pop() {
            if out.insert(v) {
                work.extend(s[&v].iter().copied().filter(|x| s.contains_key(x)));
            }
        }
        out
    }

    /// A tagged array index advanced by ++ under a fixed upper bound.
    /// Entry requires an exact integer. Check its range there unless the
    /// first instruction is a checked read that proves the range before
    /// arithmetic. Every copied back edge has read at i, so 0 <= i < len
    /// <= UINT32_MAX and i + 1 is exact. Ordinary edges recheck i. The
    /// upper bound stays a Number to allow fractional limits.
    fn tagged_counter(&self, tagged: &FxHashSet<LVal>, sw: &switch::Switches) -> Option<Vec<LVal>> {
        let blocks = &self.f.blocks;
        let header = &blocks[self.h as usize];
        let LTerm::Branch(c, t, _, e, _) = &header.term else { return None };
        let &LOp::VCmp(BinOp::Lt, i, end) = *self.defs.get(c)? else { return None };
        let pos = header.params.iter().position(|&p| p == i)?;
        if !self.set.contains(t) || self.set.contains(e) || !self.inner.is_empty()
            || !tagged.contains(&i) || self.f.tys[end as usize] != LTy::V
            || self.params.contains(&end) || self.defs.contains_key(&end)
            || self.set.iter().any(|&b| sw.has(b))
        {
            return None;
        }
        let mut reads = self.always.iter().flat_map(|&b| &blocks[b as usize].insts);
        if !reads.any(|x| matches!(x.op, LOp::GetElemV(a, k) if k == i && self.root(a).is_some())) {
            return None;
        }
        let mut values = vec![i];
        for (_, args) in self.set.iter().flat_map(|&b| succ(&blocks[b as usize].term)).filter(|(t, _)| *t == self.h) {
            let next = args[pos];
            let LOp::Rt("tsn2_inc_v", xs) = self.defs.get(&next)? else { return None };
            let &[num] = xs.as_slice() else { return None };
            let LOp::Rt("tsn2_tonumeric", ys) = self.defs.get(&num)? else { return None };
            if ys.as_slice() != [i] {
                return None;
            }
            values.extend([num, next]);
        }
        Some(values)
    }

    /// the value whose shadow is `v`'s integer
    fn jof(&self, sh: &FxHashSet<LVal>, v: LVal) -> Option<LVal> {
        let v = self.canon(v);
        match self.defs.get(&v) {
            _ if sh.contains(&v) => Some(v),
            Some(LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a) | OOp::Unbox(LTy::F64, a))) => Some(self.canon(*a)).filter(|a| sh.contains(a)),
            _ => None,
        }
    }

    /// The shadowed values nothing in the copy reads as a double or a tagged value: they are not computed there (the places
    /// that leave the copy make them from the shadows).
    fn sunk(&self, arrs: &[Arr], sh: &FxHashSet<LVal>, sw: &switch::Switches) -> FxHashSet<LVal> {
        let f = self.f;
        if sh.is_empty() {
            return Default::default();
        }
        let hp = &f.blocks[self.h as usize].params;
        let cand = |v: LVal| (self.jof(sh, v).is_some() || (self.defs.contains_key(&v) && self.div(v).is_some_and(|(a, _)| self.jof(sh, a).is_some()))) && (!self.inv.contains(&v) || (self.params.contains(&v) && self.canon(v) != v && !hp.contains(&v))) && (self.params.contains(&v) || self.defs.get(&v).is_some_and(|op| access(op).is_none() || self.int_elem(arrs, op)));
        let mut edges: Vec<(LVal, LVal)> = Vec::new(); // (parameter, argument) on the copy's edges
        for &b in &self.set {
            let mut e: Vec<(u32, &Vec<LVal>)> = succ(&f.blocks[b as usize].term);
            e.extend(sw.edges(b));
            edges.extend(e.into_iter().filter(|(t, _)| self.set.contains(t)).flat_map(|(t, a)| f.blocks[t as usize].params.iter().copied().zip(a.iter().copied())));
        }
        let can_mat = |q: LVal, a: LVal| self.jof(sh, a).is_some() && matches!(f.tys[q as usize], LTy::F64 | LTy::V);
        let mut work: Vec<LVal> = edges.iter().filter(|(q, a)| !cand(*q) && !can_mat(*q, *a)).map(|(_, a)| *a).collect();
        let mut u = Vec::new();
        for &b in &self.set {
            work.extend(sw.value(b));
            for i in &f.blocks[b as usize].insts {
                if (cand(i.dst) && access(&i.op).is_none() && strcc(&i.op).is_none()) || self.int_cmp(sh, &i.op).is_some() {
                    continue;
                }
                u.clear();
                emit_gc::uses(f, &i.op, &mut u);
                let ix = access(&i.op).or_else(|| strcc(&i.op)).map(|x| x.1).filter(|k| sh.contains(&self.canon(*k)) && u.iter().filter(|x| **x as LVal == *k).count() == 1);
                let bit_read = self.bit_reads(sh, i);
                let store = stored(&i.op).filter(|x| self.int_elem(arrs, &i.op) && self.jof(sh, *x).is_some());
                work.extend(u.iter().map(|x| *x as LVal).filter(|x| Some(*x) != ix && Some(*x) != store && !bit_read(*x)));
            }
        }
        let mut need: FxHashSet<LVal> = FxHashSet::default();
        while let Some(v) = work.pop() {
            if !need.insert(v) || !cand(v) {
                continue;
            }
            if self.params.contains(&v) {
                work.extend(edges.iter().filter(|(q, a)| *q == v && !can_mat(*q, *a)).map(|(_, a)| *a));
            } else if let Some(op) = self.defs.get(&v) {
                u.clear();
                emit_gc::uses(f, op, &mut u);
                work.extend(u.iter().map(|x| *x as LVal));
            }
        }
        self.params.iter().chain(self.defs.keys()).copied().filter(|v| cand(*v) && !need.contains(v)).collect()
    }

    fn int_const(&self, v: LVal) -> Option<i64> {
        match self.defs.get(&self.canon(v))? {
            LOp::ConstF64(x) if *x == x.trunc() && x.abs() < 1e10 && (*x != 0.0 || x.is_sign_positive()) => Some(*x as i64), // (-0 has no shadow)
            _ => None,
        }
    }

    /// a double that is an integer by itself: a constant, a converted integer
    fn jleaf(&self, v: LVal) -> Option<Result<i64, LVal>> {
        if let Some(k) = self.int_const(v) {
            return Some(Ok(k));
        }
        match self.defs.get(&self.canon(v))? {
            LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, LTy::F64, a)) => Some(Err(*a)),
            LOp::BoxF64(a) => self.jleaf(*a),
            _ => None,
        }
    }

    /// the array (of `arrays()`) whose length the value is
    fn lenof(&self, v: LVal) -> Option<usize> {
        let v = self.canon(v);
        match self.defs.get(&v)? {
            LOp::Opt(OOp::GetM(..)) => self.lens.get(&v).copied(),
            LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a)) => self.lenof(*a),
            _ => None,
        }
    }

    /// a comparison of two integers: shadows, constants, lengths (at least one shadow)
    fn int_cmp(&self, sh: &FxHashSet<LVal>, op: &LOp) -> Option<(BinOp, LVal, LVal)> {
        let (op, a, b) = match op {
            LOp::F64Cmp(op, a, b) | LOp::VCmp(op, a, b) => (*op, *a, *b),
            LOp::Opt(OOp::StrictEqNum(eq, a, b)) => (if *eq { BinOp::StrictEq } else { BinOp::StrictNe }, *a, *b),
            _ => return None,
        };
        let leaf = |v: LVal| self.jleaf(v).is_some() || self.lenof(v).is_some();
        let shadow = |v: LVal| self.jof(sh, v).is_some();
        ((shadow(a) || leaf(a)) && (shadow(b) || leaf(b)) && (shadow(a) || shadow(b))).then_some((op, a, b))
    }

    /// the C expression of a value's integer
    fn jx(&self, sh: &FxHashSet<LVal>, fr: &emit_gc::Frame, v: LVal) -> Option<String> {
        let v = self.canon(v);
        if let Some(a) = self.jof(sh, v) {
            return Some(format!("J{}_{a}", self.tag));
        }
        if let Some(n) = self.lenof(v) {
            return Some(format!("(int64_t)N{}_{n}", self.tag));
        }
        self.jleaf(v).map(|x| match x {
            Ok(k) => k.to_string(),
            Err(a) => format!("(int64_t){}", fr.v(a)),
        })
    }

    /// after instruction `i`: its value's shadow
    fn shadow_c(&self, o: &mut String, sh: &FxHashSet<LVal>, fr: &emit_gc::Frame, i: &LInst) {
        if !sh.contains(&i.dst) || self.inv_load(i.dst) {
            return;
        }
        let x = match &i.op {
            LOp::F64Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), a, b) => format!("{} {} {}", self.jx(sh, fr, *a).unwrap(), binop_c(*op), self.jx(sh, fr, *b).unwrap()),
            LOp::F64Neg(a) => format!("-({})", self.jx(sh, fr, *a).unwrap()),
            LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a) | OOp::Unbox(LTy::F64, a)) => self.jx(sh, fr, *a).unwrap(),
            _ => unreachable!(),
        };
        let _ = writeln!(o, "  J{}_{} = {x};", self.tag, i.dst);
    }

    /// the value an index is computed from by adding constants
    fn jlin(&self, v: LVal) -> (LVal, i64) {
        let v = self.canon(v);
        match self.defs.get(&v) {
            Some(LOp::F64Bin(BinOp::Add, a, b)) => match (self.int_const(*a), self.int_const(*b)) {
                (_, Some(k)) => {
                    let (r, o) = self.jlin(*a);
                    (r, o.saturating_add(k))
                }
                (Some(k), None) => {
                    let (r, o) = self.jlin(*b);
                    (r, o.saturating_add(k))
                }
                _ => (v, 0),
            },
            Some(LOp::F64Bin(BinOp::Sub, a, b)) => match self.int_const(*b) {
                Some(k) => {
                    let (r, o) = self.jlin(*a);
                    (r, o.saturating_sub(k))
                }
                None => (v, 0),
            },
            Some(LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a))) => self.jlin(*a),
            Some(LOp::Rt(n, xs)) if *n == "tsn2_tonumeric" => self.jlin(xs[0]),
            Some(LOp::Rt(n, xs)) if *n == "tsn2_inc_v" => {
                let (r, o) = self.jlin(xs[0]);
                (r, o.saturating_add(1))
            }
            Some(LOp::Rt(n, xs)) if *n == "tsn2_dec_v" => {
                let (r, o) = self.jlin(xs[0]);
                (r, o.saturating_sub(1))
            }
            _ => (v, 0),
        }
    }

    /// the copied blocks on every way from the header `d` (of the copy or of a loop in it) back to it
    fn always_in(&self, d: u32) -> Vec<u32> {
        if d == self.h {
            return self.always.iter().copied().collect();
        }
        // is there a way back without `b`? (not through the outermost header: that starts the inner loop again)
        let back = |b: u32| -> bool {
            let mut seen: FxHashSet<u32> = FxHashSet::default();
            let mut work = vec![d];
            while let Some(x) = work.pop() {
                for (t, _) in succ(&self.f.blocks[x as usize].term) {
                    if t == d {
                        return true;
                    }
                    if t != b && t != self.h && self.set.contains(&t) && seen.insert(t) {
                        work.push(t);
                    }
                }
            }
            false
        };
        self.set.iter().copied().filter(|&b| b == d || !back(b)).collect()
    }

    /// A loop that is a switch (an interpreter, a state machine): the way from the header to the switch is repeated at every
    /// back edge, so that each has an indirect jump of its own, which the processor predicts by itself.
    fn dispatch(&self, texts: &mut [(u32, String)], sw: &switch::Switches) {
        let (f, h, g) = (self.f, self.h, &self.tag);
        let goto = |t: u32| format!("goto f{g}_{t};");
        let preds = |t: u32| self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)).filter(|(x, _)| *x == t).count();
        for d in std::iter::once(h).chain(self.set.iter().copied().filter(|b| self.inner.contains(b))) {
            // header → switch
            let mut way = vec![d];
            while let Some(&x) = way.last()
                && !sw.has(x)
                && way.len() < 4
            {
                let mut next = succ(&f.blocks[x as usize].term).into_iter().map(|x| x.0).filter(|t| self.set.contains(t) && *t != d && preds(*t) == 1 && (sw.has(*t) || matches!(f.blocks[*t as usize].term, LTerm::Jump(..))));
                let Some(t) = next.next() else { break };
                way.push(t);
            }
            let s = *way.last().unwrap();
            if !sw.has(s) || way.iter().map(|b| f.blocks[*b as usize].insts.len()).sum::<usize>() > 20 {
                continue;
            }
            let text = |texts: &[(u32, String)], b: u32| texts.iter().find(|t| t.0 == b).unwrap().1.clone();
            let mut t = text(texts, d);
            for &b in &way[1..] {
                t = t.replace(&goto(b), &format!("\n{}", text(texts, b)));
            }
            // the empty blocks before the header, and what goes there
            let mut to: Vec<(u32, String)> = vec![(d, t)];
            let mut k = 0;
            while k < to.len() {
                let (x, xt) = to[k].clone();
                for &b in &self.set {
                    if matches!(&f.blocks[b as usize].term, LTerm::Jump(t, _) if *t == x) && f.blocks[b as usize].insts.is_empty() && !way.contains(&b) && !to.iter().any(|t| t.0 == b) {
                        to.push((b, text(texts, b).replace(&goto(x), &xt)));
                    }
                }
                k += 1;
            }
            let from: Vec<u32> = self.set.iter().copied().filter(|b| !way.contains(b) && !to.iter().any(|t| t.0 == *b)).collect();
            let n: usize = from.iter().map(|b| text(texts, *b)).map(|x| to.iter().map(|t| x.matches(&goto(t.0)).count()).sum::<usize>()).sum();
            if !(2..=32).contains(&n) {
                continue;
            }
            for (_, x) in texts.iter_mut().filter(|x| from.contains(&x.0)) {
                // (in two steps: the gotos of what is put in stay)
                for (n, (t, _)) in to.iter().enumerate() {
                    *x = x.replace(&goto(*t), &format!("\0{n};"));
                }
                for (n, (_, c)) in to.iter().enumerate() {
                    *x = x.replace(&format!("\0{n};"), &format!("\n{c}"));
                }
            }
        }
    }

    /// the arrays kept in locals: the same on every iteration, and accessed on every iteration or proven arrays
    /// `also`: roots of arrays that are kept in locals though not every turn reads or writes them.
    fn arrays(&self, also: &[Root]) -> Vec<Arr> {
        let mut arrs: Vec<Arr> = Vec::new();
        for &b in &self.set {
            for i in &self.f.blocks[b as usize].insts {
                if let Some((a, _)) = access(&i.op)
                    && let Some(root) = self.root(a)
                    && (self.always.contains(&b) || !checked(&i.op) || also.contains(&root) || matches!(i.op, LOp::Opt(OOp::DvGet { .. })))
                    && !arrs.iter().any(|x| x.root == root)
                {
                    arrs.push(Arr { root, table: None, always: false, num: false, mark: false, frozen: false, ta: Ta::No });
                }
            }
        }
        for a in &mut arrs {
            for i in self.set.iter().flat_map(|&b| &self.f.blocks[b as usize].insts).filter(|i| access(&i.op).is_some_and(|x| self.root(x.0) == Some(a.root))) {
                let t = match &i.op {
                    LOp::GetElemV(..) | LOp::SetElemV(..) => Some(Ta::Any),
                    LOp::Opt(OOp::TaGet(_, _, ek, _) | OOp::TaSet(_, _, _, ek)) => Some(Ta::Kind(*ek)),
                    LOp::Opt(OOp::DvGet { .. }) => Some(Ta::Dv),
                    _ => None,
                };
                a.ta = match (a.ta, t) {
                    (_, None) => {
                        a.ta = Ta::No;
                        break; // proven an array
                    }
                    (Ta::Dv, Some(Ta::Dv)) | (Ta::No, Some(Ta::Dv)) => Ta::Dv,
                    (Ta::Dv, _) | (_, Some(Ta::Dv)) => {
                        a.ta = Ta::No;
                        break;
                    }
                    (Ta::Kind(k), _) => Ta::Kind(k),
                    (_, Some(t)) => t,
                };
            }
            a.num |= matches!(a.ta, Ta::Kind(_) | Ta::Dv);
        }
        arrs
    }

    /// one induction variable and the accesses (array, offset) it makes on every iteration
    fn range(&self, arrs: &[Arr]) -> Option<(LVal, Vec<(usize, i64)>)> {
        let f = self.f;
        let mut best: Option<(LVal, Vec<(usize, i64)>)> = None;
        for iv in self.rising() {
            let mut acc: Vec<(usize, i64)> = Vec::new();
            for &b in self.set.iter().filter(|b| self.always.contains(b)) {
                for i in &f.blocks[b as usize].insts {
                    if !matches!(i.op, LOp::Opt(OOp::DvGet { .. }))
                        && let Some((a, k)) = access(&i.op)
                        && matches!(f.tys[k as usize], LTy::I32 | LTy::I64)
                        && let Some(n) = self.root(a).and_then(|r| arrs.iter().position(|a| a.root == r))
                        && let (r, off) = self.lin(k)
                        && r == iv
                        && !acc.contains(&(n, off))
                    {
                        acc.push((n, off));
                    }
                }
            }
            if !acc.is_empty() && best.as_ref().is_none_or(|x| x.1.len() < acc.len()) {
                best = Some((iv, acc));
            }
        }
        best
    }

    /// header parameters that only grow: every back edge passes the parameter plus a constant >= 0
    fn rising(&self) -> Vec<LVal> {
        let f = self.f;
        let hp = &f.blocks[self.h as usize].params;
        let back: Vec<&Vec<LVal>> = self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)).filter(|(t, _)| *t == self.h).map(|(_, a)| a).collect();
        (0..hp.len()).filter(|&k| matches!(f.tys[hp[k] as usize], LTy::I32 | LTy::I64) && !self.inv.contains(&hp[k]) && back.iter().all(|a| { let (r, o) = self.lin(a[k]); r == hp[k] && o >= 0 })).map(|k| hp[k]).collect()
    }
}

// Require every intermediate to fit, so all casts are identities. No -0.
fn i32_constant(defs: &FxHashMap<LVal, &LOp>, v: LVal, depth: u8) -> Option<i32> {
    let next = depth.checked_sub(1)?;
    match defs.get(&v)? {
        LOp::ConstF64(x) if *x == (*x as i32) as f64 && (*x != 0.0 || x.is_sign_positive()) => Some(*x as i32),
        LOp::Opt(OOp::ConstI32(x)) => Some(*x),
        LOp::BoxF64(x) | LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64 | LTy::F64, LTy::I32 | LTy::I64 | LTy::F64, x)) => i32_constant(defs, *x, next),
        LOp::Opt(OOp::IntNeg(x)) => i32_constant(defs, *x, next)?.checked_neg(),
        _ => None,
    }
}

/// A constant integer table read at a bounded counter. Prove this for the
/// whole function, including ordinary and exceptional paths. An out-of-range
/// read could leak an otherwise private literal to a prototype getter.
fn integer_table(f: &LFunc, h: u32, a: LVal, defs: &FxHashMap<LVal, &LOp>) -> Option<Vec<i32>> {
    let LOp::NewArr(xs) = defs.get(&a)? else { return None };
    if xs.is_empty() || xs.len() > 32 {
        return None;
    }
    let int = |x| i32_constant(defs, x, 10);
    let head = &f.blocks[h as usize];
    let LTerm::Branch(c, t, _, e, _) = &head.term else { return None };
    let LOp::Opt(OOp::IntCmp(BinOp::Lt, x, y)) = defs.get(c)? else { return None };
    let strip = |v| match defs.get(&v) {
        Some(LOp::Opt(OOp::Conv(LTy::I32, LTy::I64, p))) => *p,
        _ => v,
    };
    let iv = strip(*x);
    let pos = head.params.iter().position(|v| *v == iv)?;
    if !(1..=xs.len() as i32).contains(&int(*y)?) || f.tys[iv as usize] != LTy::I32 {
        return None;
    }
    if !f.blocks[*t as usize].insts.iter().any(|i| matches!(i.op, LOp::Opt(OOp::ArrGetIN(r, k, _)) if r == a && strip(k) == iv))
        || exc::reads(f).into_iter().filter(|v| *v == a).count() != 1
        || head.insts.iter().any(|i| matches!(i.exc, LExc::To(..)))
    {
        return None;
    }
    // Delete the true edge. Every remaining path from entry or the
    // header must miss both the read and every increment back edge.
    let mut unguarded = FxHashSet::default();
    let mut work = vec![0, h];
    while let Some(b) = work.pop() {
        if unguarded.insert(b) {
            if b == h {
                work.push(*e);
            } else {
                work.extend(exc::succs(&f.blocks[b as usize]).into_iter().map(|x| x.0));
            }
        }
    }
    if unguarded.contains(t) {
        return None;
    }
    for (b, block) in f.blocks.iter().enumerate() {
        for (_, args) in exc::succs(block).into_iter().filter(|x| x.0 == h) {
            let v = *args.get(pos)?;
            if int(v).is_some_and(|x| x >= 0) {
                continue;
            }
            let LOp::Opt(OOp::Conv(LTy::I64, LTy::I32, sum)) = defs.get(&v)? else { return None };
            let LOp::Opt(OOp::IntBin(BinOp::Add, i, step)) = defs.get(sum)? else { return None };
            if unguarded.contains(&(b as u32)) || strip(*i) != iv || int(*step) != Some(1) {
                return None;
            }
        }
    }
    xs.iter().copied().map(int).collect()
}

/// An array kept in locals over the copy: `E<h>_<k>` (elements), `N<h>_<k>` (length).
struct Arr {
    table: Option<Vec<i32>>,
    root: Root,
    /// An element access in an always-executed block may omit its bounds check.
    always: bool,
    /// read as numbers: the entry checks that every element is one
    num: bool,
    /// booleans / undefined / null are stored: the entry marks it (tsn2_arr_mark_nn), the copy just stores
    mark: bool,
    /// not proven an array of the program's own: stores need a check that it is not frozen / sealed
    frozen: bool,
    ta: Ta,
}

/// Whether an Arr may be a typed array of numbers: then its elements are at `P<h>_<k>`.
#[derive(Clone, Copy, PartialEq)]
enum Ta {
    No,
    /// the entry finds out: element kind `K<h>_<k>`, TSN2P_ARR for an array
    Any,
    /// of this element kind
    Kind(u32),
    /// an integer typed array, of kind `K<h>_<k>`
    Int,
    /// a plain DataView (`tsn2_isdv0`): `P<h>_<k>` = data ptr, `N<h>_<k>` = byteLength
    Dv,
}

impl Arr {
    /// certainly a typed array or DataView
    fn typed(&self) -> bool {
        matches!(self.ta, Ta::Kind(_) | Ta::Int | Ta::Dv)
    }
}

/// `app=off` (TSN_V2_OPT): no in-loop append (`elem`)
fn app_on() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| std::env::var("TSN_V2_OPT").unwrap_or_default().split(',').all(|t| t.trim() != "app=off"))
}

/// A pair of exact integer bounds and the values carried through their join.
#[derive(Clone, Copy, PartialEq)]
struct Interval {
    lo: LVal,
    hi: LVal,
    sum: LVal,
    mid: LVal,
    key: LVal,
    next: LVal,
    join: [LVal; 2],
}

impl Loop<'_> {
    /// On the true edge 0 <= lo < hi <= UINT32_MAX, so lo + hi < 2^33
    /// and its half is exact in binary64. Hence lo <= mid < hi, and either
    /// update preserves the entry bounds. The read still checks the array
    /// length, which can be smaller than hi. Only the built-in floor qualifies.
    fn interval(&self, sw: &switch::Switches) -> Option<Interval> {
        let block = |b: u32| &self.f.blocks[b as usize];
        let head = block(self.h);
        let LTerm::Branch(c, t, _, e, _) = &head.term else { return None };
        let (LOp::VCmp(BinOp::Lt, x, y) | LOp::F64Cmp(BinOp::Lt, x, y)) = *self.defs.get(c)? else { return None };
        let unbox = |v| match self.defs.get(&v) {
            Some(LOp::BoxF64(a)) => *a,
            _ => v,
        };
        let (lo, hi) = (unbox(*x), unbox(*y));
        let pos = |v| head.params.iter().position(|&p| p == v);
        let (low, high) = (pos(lo)?, pos(hi)?);
        if lo == hi || !self.set.contains(t) || self.set.contains(e) || !self.inner.is_empty() {
            return None;
        }
        // One invariant array, one read below the test. No calls, writes or
        // switches. Tagged arithmetic and comparisons exit before coercion.
        let mut read = None;
        for &b in &self.set {
            if sw.has(b) { return None; }
            for i in &block(b).insts {
                match i.op {
                    LOp::GetElemV(a, k) | LOp::Opt(OOp::ArrGetD(a, k, _))
                        if b != self.h && read.is_none() && self.always.contains(&b) => {
                        self.root(a)?;
                        read = Some(k);
                    }
                    LOp::ConstF64(_) | LOp::ConstUndef | LOp::BoxF64(_) | LOp::ToNumMixV(_)
                    | LOp::VAdd(..) | LOp::F64Bin(BinOp::Add | BinOp::Div, ..)
                    | LOp::Opt(OOp::MathFn("tsn2p_floor", _)) | LOp::VCmp(..) | LOp::F64Cmp(..) => {}
                    _ => return None,
                }
            }
        }
        let key = read?;
        let mid = unbox(key);
        let LOp::Opt(OOp::MathFn("tsn2p_floor", q)) = *self.defs.get(&mid)? else { return None };
        let LOp::F64Bin(BinOp::Div, n, two) = *self.defs.get(q)? else { return None };
        if self.int_const(*two) != Some(2) { return None; }
        let sum = match self.defs.get(n)? {
            LOp::ToNumMixV(s) => *s,
            _ => *n,
        };
        let (LOp::VAdd(a, b) | LOp::F64Bin(BinOp::Add, a, b)) = *self.defs.get(&sum)? else { return None };
        if (unbox(*a), unbox(*b)) != (lo, hi) { return None; }

        // A single latch forwards the joined pair. Check every incoming
        // edge as a pair so the untouched bound belongs to the same turn.
        let edges = || self.set.iter().flat_map(|&b| succ(&block(b).term).into_iter().map(move |(t, a)| (b, t, a)));
        let mut back = edges().filter(|&(_, t, _)| t == self.h);
        let (latch, _, args) = back.next()?;
        let join = [args[low], args[high]];
        if back.next().is_some() || !block(latch).insts.is_empty() || block(latch).params != join { return None; }
        let (mut left, mut right) = (false, None);
        for (_, _, a) in edges().filter(|&(_, t, _)| t == latch) {
            if a[0] == lo && unbox(a[1]) == mid {
                left = true;
            } else if a[1] == hi && right.is_none()
                && let Some(LOp::F64Bin(BinOp::Add, m, one)) = self.defs.get(&unbox(a[0]))
                && *m == mid && self.int_const(*one) == Some(1) {
                right = Some(unbox(a[0]));
            } else {
                return None;
            }
        }
        left.then_some(Interval { lo, hi, sum, mid, key, next: right?, join })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CopyMode {
    U8,
    Ints,
    Interval(Interval),
    Gen,
}

pub fn plan(f: &LFunc, fr: &emit_gc::Frame, strs: &Strings, sw: &switch::Switches) -> Plan {
    let mut p = Plan::default();
    if std::env::var("TSN_V2_FAST").is_ok_and(|v| v == "0") {
        return p;
    }
    let mut loops = find(f, strs);
    p.headers = loops.iter().map(|l| l.h).collect();
    for l in &mut loops {
        if l.hoist_fields && l.set.iter().any(|&b| sw.has(b)) {
            l.hoist_fields = false; // only the block edges analyzed by the loop
        }
        let mut entry = "";
        let ints = l.ints();
        if let Some(r) = &ints {
            let ninsts: usize = l.set.iter().map(|&b| f.blocks[b as usize].insts.len()).sum();
            let u8_limit = if l.inner.is_empty() { 600 } else { 1000 };
            let has_any = ninsts <= u8_limit && l.arrays(r).iter().any(|a| a.ta == Ta::Any);
            if has_any {
                emit(&mut p, l, fr, strs, sw, Some(r), CopyMode::U8, entry);
                entry = "i";
            }
            emit(&mut p, l, fr, strs, sw, Some(r), CopyMode::Ints, entry);
            entry = "g";
        }
        l.hoist_fields = false; // on an entry miss use the original fast and ordinary paths
        if let Some(bounds) = l.interval(sw) {
            emit(&mut p, l, fr, strs, sw, None, CopyMode::Interval(bounds), entry);
            entry = "d";
        }
        emit(&mut p, l, fr, strs, sw, None, CopyMode::Gen, entry);
    }
    p
}

/// Check the actual view before forming its pointer, even for an empty
/// buffer. Both initial field reads and ordinary loop re-entry use this.
fn field_view(o: &mut String, x: &str, id: &str, ek: u32, miss: &str) {
    let _ = writeln!(o, "  if (__builtin_expect(!tsn2p_is_ta({x}, {ek}), 0)) goto {miss};");
    let _ = writeln!(o, "  {{ TsnTA2 *T_ = tsn2_ta({x}); if (!tsn2_is_abuf(T_->ab)) goto {miss}; const TsnAB2 *B_ = tsn2_abuf(T_->ab); \
        if (B_->shared || B_->detached || !B_->p || T_->off > B_->len || T_->len > (B_->len - T_->off) / tsn2_ek_size[T_->ek]) goto {miss}; \
        if (__builtin_expect(T_->len > UINT32_MAX, 0)) goto {miss}; P{id} = tsn2_ta_ptr(T_); N{id} = (uint32_t)T_->len; }}");
}

/// Extend the integer copy backwards through a straight-line, read-only
/// method entry. A proven InstGet already requires this exact inline own
/// data slot (including under TSN2_VERIFY). No call, mutation or allocation
/// may intervene. Keep the original SSA results, and resume *at* a failed
/// operation. The ordinary edge always goes through full validation again.
fn field_entry(p: &mut Plan, l: &Loop, fr: &emit_gc::Frame, strs: &Strings, arrs: &[Arr], sh: &FxHashSet<LVal>) -> Option<FxHashSet<LVal>> {
    let (f, g) = (l.f, &l.tag);
    let b = &f.blocks[0];
    let LTerm::Jump(t, args) = &b.term else { return None };
    if *t != l.h || l.set.contains(&0) || b.insts.len() + l.defs.len() > MAX_INSTS || !b.params.is_empty() {
        return None;
    }
    let mut body = String::from("  if (__builtin_expect(tsn2_pend, 0)) goto b0;\n");
    let mut side = Vec::new();
    let mut receivers = FxHashSet::default();
    let mut fields = FxHashMap::default();
    let mut views = FxHashSet::default();
    let mut reads = FxHashSet::default();
    for (j, i) in b.insts.iter().enumerate() {
        if matches!(i.exc, LExc::To(..)) {
            return None;
        }
        let lab = format!("s0_{j}");
        match &i.op {
            LOp::This => { receivers.insert(i.dst); }
            LOp::Opt(OOp::InstGet { proven: true, o, slot, k, .. })
                if *k != u32::MAX && receivers.contains(o) => {
                fields.insert(i.dst, Root::ThisField { slot: *slot, key: *k });
            }
            LOp::Opt(OOp::TaGet(a, ix, ek @ 0..=6, 0 | 1 | 3))
                if matches!(f.tys[*ix as usize], LTy::I64 | LTy::F64) => {
                let root = *fields.get(a)?;
                let n = arrs.iter().position(|v| v.root == root && v.ta == Ta::Kind(*ek))?;
                let Root::ThisField { slot, .. } = root else { unreachable!() };
                let id = format!("{g}_{n}");
                if views.insert(n) {
                    let _ = writeln!(body, "  F{g}_{slot} = {};", fr.v(*a));
                    field_view(&mut body, fr.v(*a), &id, *ek, &lab);
                }
                let hoist = Hoist { id, num: true, mark: false, ta: Ta::Kind(*ek) };
                let int = sh.contains(&i.dst).then(|| format!("J{g}_{}", i.dst));
                // For a tagged read at an integer key the complete miss
                // result is undefined (tsn2p_ta_get_i). Keep that result
                // when no shadow depends on it. It proves no number fact.
                let optional = int.is_none() && f.tys[*ix as usize] == LTy::I64 && f.tys[i.dst as usize] == LTy::V;
                let code = elem(l, fr, i, &lab, Some(hoist), optional, None, &reads, int, false, None);
                if optional {
                    let _ = writeln!(body, "  if ((uint64_t){} >= N{g}_{n}) {} = TSN2_UNDEF; else {code}", fr.v(*ix), fr.v(i.dst));
                } else {
                    let _ = writeln!(body, "  {code}");
                    reads.insert(i.dst);
                }
                side.push((0, j));
                continue;
            }
            LOp::ToNumV(_) | LOp::ToNumMixV(_) | LOp::Opt(OOp::ToNumPrim(_)) => {
                let code = other(f, fr, strs, i, &lab, &|x| reads.contains(&x));
                let _ = writeln!(body, "  {code}");
                side.push((0, j));
                continue;
            }
            LOp::Param(_) | LOp::ConstF64(_) | LOp::BoxF64(_) | LOp::F64Bin(BinOp::Add | BinOp::Sub, ..)
            | LOp::Opt(OOp::ConstI32(_) | OOp::Conv(..) | OOp::IntBin(..) | OOp::BitBin(..)
                | OOp::ToI32(LTy::I32 | LTy::I64 | LTy::F64, _)) => {}
            _ => return None,
        }
        inst_c(&mut body, f, fr, strs, i, false, false);
    }
    if views.len() != arrs.len() || views.is_empty() {
        return None;
    }
    let _ = writeln!(body, "  {}goto fe{g};", copies(f, fr, *t, args));
    p.entry = body;
    p.side.extend(side);
    Some(reads)
}

/// A checked live-in holds the value from *before* the edge. A shared
/// tail may read that snapshot only if every incoming copy preserves it.
fn preserves_source<'a>(x: LVal, mut incoming: impl Iterator<Item = EdgeCopies<'a>>) -> bool {
    incoming.all(|edge| edge.source_after(x) == x)
}

/// Extend only the guarded copy's outgoing edges through an uninterrupted
/// prefix of stores to the same own fields. No calls, allocation, coercion
/// or other effects may intervene while those cached views are in use.
fn field_tails(p: &mut Plan, l: &Loop, fr: &emit_gc::Frame, arrs: &[Arr], sh: &FxHashSet<LVal>) -> FxHashSet<u32> {
    let (f, g) = (l.f, &l.tag);
    let mut tails = FxHashSet::default();
    if !l.hoist_fields {
        return tails;
    }
    // Field hoisting excludes switch lowering. These are the same exits
    // that the edge emitter routes to a shared tail.
    let exits: Vec<_> = l.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term))
        .filter(|(t, _)| !l.set.contains(t) && !p.headers.contains(t)).collect();
    for &(t, _) in &exits {
        if tails.contains(&t) {
            continue;
        }
        let params = &f.blocks[t as usize].params;
        let incoming = exits.iter().filter_map(|&(dst, args)| (dst == t).then_some(EdgeCopies { params, args }));
        let mut body = String::new();
        let mut j = 0;
        for group in f.blocks[t as usize].insts.chunks_exact(3) {
            let [recv, get, set] = group else { unreachable!() };
            let (LOp::This, LOp::Opt(OOp::InstGet { proven: true, o, slot, k, .. }), LOp::Opt(OOp::TaSet(a, ix, x, ek))) =
                (&recv.op, &get.op, &set.op) else { break };
            // elem rechecks a restored double index, without assuming
            // that an incoming edge preserved its shadow.
            let index = f.tys[*ix as usize] == LTy::I64
                || (f.tys[*ix as usize] == LTy::F64 && sh.contains(ix) && f.blocks[l.h as usize].params.contains(ix));
            if *o != recv.dst || *a != get.dst || *ek > 6 || !index || group.iter().any(|i| matches!(i.exc, LExc::To(..))) {
                break;
            }
            let root = Root::ThisField { slot: *slot, key: *k };
            let Some(n) = arrs.iter().position(|a| a.root == root && a.ta == Ta::Kind(*ek)) else { break };
            let hoist = Hoist { id: format!("{g}_{n}"), num: true, mark: false, ta: Ta::Kind(*ek) };
            let int = (sh.contains(x) && !l.defs.contains_key(x) && !l.params.contains(x)
                && preserves_source(*x, incoming.clone())).then(|| format!("J{g}_{x}"));
            // Restore ordinary SSA destinations and resume at this TaSet on
            // a bounds or number miss. Earlier stores must never be replayed.
            let at = j + 2;
            p.side.insert((t, at));
            let code = elem(l, fr, set, &format!("s{t}_{at}"), Some(hoist), false, None, &Default::default(), int, false, None);
            let _ = writeln!(body, "  {} = this_; {} = F{g}_{slot};", fr.v(recv.dst), fr.v(get.dst));
            let _ = writeln!(body, "  {code} {} = TSN2_UNDEF;", fr.v(set.dst));
            j += 3;
        }
        if j != 0 {
            tails.insert(t);
            p.side.insert((t, j));
            let _ = writeln!(p.text, "ft{g}_{t}:;\n  if (__builtin_expect(tsn2_pend, 0)) goto b{t};\n{body}  goto s{t}_{j};");
        }
    }
    tails
}

/// Recognize a signed counter comparison without looking through alias
/// parameters, narrowing casts, arithmetic, or a potentially mutable bound.
fn counter_limit(l: &Loop, defs: &FxHashMap<LVal, &LOp>) -> Option<(LVal, i32)> {
    let head = &l.f.blocks[l.h as usize];
    if !head.insts.iter().all(|i| matches!(i.op,
        LOp::ConstF64(_) | LOp::Opt(OOp::ConstI32(_) | OOp::Conv(..) | OOp::IntCmp(..)))) {
        return None;
    }
    let LTerm::Branch(c, t, _, e, _) = &head.term else { return None };
    let LOp::Opt(OOp::IntCmp(BinOp::Lt, x, y)) = defs.get(c)? else { return None };
    let iv = match defs.get(x) {
        Some(LOp::Opt(OOp::Conv(LTy::I32, LTy::I64, p))) => *p,
        _ => *x,
    };
    (head.params.contains(&iv) && l.f.tys[iv as usize] == LTy::I32 && l.set.contains(t) && !l.set.contains(e))
        .then_some((iv, i32_constant(defs, *y, 10)?))
}

/// Carry a materialized uint32 index through consecutive integer stores and
/// pure arithmetic on the same index. Only the integer copy, without switches.
/// The ordinary SSA values (including any fractional quotient) remain available.
fn index_tails(p: &mut Plan, l: &Loop, fr: &emit_gc::Frame, strs: &Strings, sh: &FxHashSet<LVal>, live: &Live, defs: &FxHashMap<LVal, &LOp>) -> FxHashSet<u32> {
    let (f, g) = (l.f, &l.tag);
    let mut tails = FxHashSet::default();
    let exits: Vec<_> = l.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term))
        .filter(|(t, _)| !l.set.contains(t) && !p.headers.contains(t)).collect();
    for &(t, _) in &exits {
        let block = &f.blocks[t as usize];
        let Some(LOp::Opt(OOp::TaSet(_, ix, _, _))) = block.insts.first().map(|i| &i.op) else { continue };
        let ix = *ix;
        let incoming = exits.iter().filter_map(|&(dst, args)| (dst == t).then_some(EdgeCopies { params: &block.params, args }));
        // mk() reconstructs a live sunk operand from this very J. Otherwise
        // accept only an unchanged entry snapshot. Never use a truncated div.
        let restored = &live.into[t as usize];
        let exact = |x| sh.contains(&x) && l.canon(x) == x && preserves_source(x, incoming.clone())
            && (restored.contains(&x) || (!l.defs.contains_key(&x) && !l.params.contains(&x)));
        if tails.contains(&t) || f.tys[ix as usize] != LTy::F64 || !restored.contains(&ix) || !exact(ix) {
            continue;
        }
        let mut body = String::new();
        let mut end = (0, 0);
        let mut stores = true;
        let positive = |v| i32_constant(defs, v, 10).is_some_and(|k| k > 0);
        // Bound code growth. Stop at the last successful specialization.
        for (j, i) in block.insts.iter().take(32).enumerate() {
            if matches!(i.exc, LExc::To(..)) {
                break;
            }
            let d = fr.v(i.dst);
            match i.op {
                LOp::Opt(OOp::TaSet(a, k, x, ek @ 0..=6)) if stores && k == ix && exact(x) => {
                    let a = fr.v(a);
                    p.side.insert((t, j));
                    let _ = writeln!(body, "  if (__builtin_expect(tsn2p_jbig(J{g}_{x}) || !tsn2p_is_ta({a}, {ek}) || (uint64_t)J{g}_{ix} >= tsn2_ta({a})->len, 0)) goto s{t}_{j};");
                    let _ = writeln!(body, "  tsn2p_tasti(tsn2_ta_ptr(tsn2_ta({a})), J{g}_{ix}, {ek}, J{g}_{x}); {d} = TSN2_UNDEF;");
                }
                LOp::F64Bin(BinOp::Mod, k, y) if k == ix && positive(y) => {
                    let _ = writeln!(body, "  {d} = (double)((uint32_t)J{g}_{ix} % (uint32_t){});", fr.v(y));
                }
                // A nonintegral quotient is >= 1/y from an integer, while
                // rounding error is <= (UINT32_MAX/y)*2^-53 < 1/y.
                LOp::Opt(OOp::MathFn("tsn2p_floor", q)) if j > 0 && block.insts[j-1].dst == q => {
                    let LOp::F64Bin(BinOp::Div, k, y) = block.insts[j-1].op else { break };
                    if k != ix || !positive(y) { break; }
                    let _ = writeln!(body, "  {d} = (double)((uint32_t)J{g}_{ix} / (uint32_t){});", fr.v(y));
                }
                LOp::ConstF64(_) | LOp::ConstUndef | LOp::F64Bin(BinOp::Sub | BinOp::Add | BinOp::Div, ..)
                | LOp::Opt(OOp::MathFn("fabs", _) | OOp::Conv(LTy::I32 | LTy::I64 | LTy::F64, LTy::I32 | LTy::F64, _)) => {
                    stores = false;
                    inst_c(&mut body, f, fr, strs, i, false, false);
                    continue;
                }
                _ => break,
            }
            end = (j + 1, body.len());
        }
        if end.0 != 0 {
            tails.insert(t);
            body.truncate(end.1);
            p.side.insert((t, end.0));
            let _ = writeln!(p.text, "it{g}_{t}:;\n  if (__builtin_expect(tsn2_pend || (uint64_t)J{g}_{ix} > UINT32_MAX, 0)) goto b{t};\n{body}  goto s{t}_{};", end.0);
        }
    }
    tails
}

/// (remainder, header parameter, modulus) for sums that need at most one
/// subtraction. The fast entry checks q in [0,d) and integral. A completed
/// turn adds an integer in [0,d] and passes the remainder back to q. Thus
/// 0 <= sum < 2d, with exact double arithmetic even for d = UINT32_MAX.
/// Keep the original SSA results, including the sign of a zero dividend.
fn reduced_sums(l: &Loop, arrs: &[Arr], sh: &FxHashSet<LVal>) -> Vec<(LVal, LVal, u32)> {
    let mut proven = Vec::new();
    if !l.defs.values().any(|op| matches!(op, LOp::F64Bin(BinOp::Mod, ..))) {
        return proven;
    }
    let head = &l.f.blocks[l.h as usize];
    let back: Vec<_> = l.set.iter().flat_map(|&b| succ(&l.f.blocks[b as usize].term))
        .filter_map(|(t, args)| (t == l.h).then_some(args)).collect();
    let Some(first) = back.first() else { return proven };
    // Visit definitions in copy order so a later sum may use a previously
    // proven remainder. Missed dependencies simply keep the original fmod.
    for i in l.set.iter().flat_map(|&b| &l.f.blocks[b as usize].insts) {
        let LOp::F64Bin(BinOp::Mod, sum, y) = i.op else { continue };
        let Some(LOp::ConstF64(d)) = l.defs.get(&y) else { continue };
        if !(1.0..=u32::MAX as f64).contains(d) || d.trunc() != *d { continue; }
        let d = *d as u32;
        let Some(LOp::F64Bin(BinOp::Add, a, b)) = l.defs.get(&sum) else { continue };
        let Some(k) = first.iter().position(|&x| x == i.dst) else { continue };
        let q = head.params[k];
        if sh.contains(&q) || sh.contains(&i.dst) || back.iter().any(|args| args[k] != i.dst) {
            continue;
        }
        let step = if *a == q { *b } else if *b == q { *a } else { continue };
        let bounded = match l.defs.get(&step) {
            Some(LOp::ConstF64(x)) => *x >= 0.0 && *x <= d as f64 && *x == x.trunc(),
            Some(LOp::Opt(OOp::TaGet(obj, _, _, 1))) => {
                // Use the entry-checked view kind, not the prediction. elem()
                // leaves this copy before an out-of-bounds or generic read.
                let kind = l.root(*obj).and_then(|r| arrs.iter().find(|a| a.root == r)).map(|a| a.ta);
                match kind {
                    Some(Ta::Kind(1 | 2)) => u8::MAX as u32 <= d,
                    Some(Ta::Kind(4)) => u16::MAX as u32 <= d,
                    Some(Ta::Kind(6)) => u32::MAX == d,
                    _ => false,
                }
            }
            _ => proven.iter().any(|&(v, _, m)| v == step && m - 1 <= d),
        };
        if bounded {
            proven.push((i.dst, q, d));
        }
    }
    proven
}

/// Try U8 and integer typed arrays, then an exact interval on a tagged
/// array when proven, with the general copy last. Each miss tries the next.
fn emit(p: &mut Plan, l: &mut Loop, fr: &emit_gc::Frame, strs: &Strings, sw: &switch::Switches, ints: Option<&Vec<Root>>, mode: CopyMode, entry: &str) {
    let (f, h) = (l.f, l.h);
    l.tag = match mode {
        CopyMode::U8 => format!("{h}u"),
        CopyMode::Ints => format!("{h}i"),
        CopyMode::Interval(_) => format!("{h}m"),
        CopyMode::Gen => h.to_string(),
    };
    let g = l.tag.clone();
    let entry = format!("p{h}{entry}");
    let miss = match mode {
        CopyMode::U8 => format!("p{h}i"),
        CopyMode::Ints => format!("p{h}g"),
        CopyMode::Interval(_) => format!("p{h}d"),
        CopyMode::Gen => format!("b{h}"),
    };
    let rx = |r: &Root| match r {
        Root::Val(v) => fr.v(*v).to_string(),
        Root::Mod(d) => gname(*d),
        Root::Local(n) => fr.local(*n).to_string(),
        Root::This => "this_".into(),
        Root::ThisField { slot, .. } => format!("F{g}_{slot}"),
        Root::Env(n) => format!("(*{})", fr.env(*n)),
        Root::Cell(c) => format!("(*{})", fr.v(*c)),
    };
    let mut arrs = l.arrays(ints.map_or(&[][..], |r| &r[..]));
    let ints = ints.is_some();
    l.lens.clear();
    if let CopyMode::Interval(_) = mode {
        debug_assert_eq!(arrs.len(), 1);
        arrs[0].ta = Ta::No;
    } else if mode == CopyMode::U8 {
        for a in arrs.iter_mut().filter(|a| a.ta == Ta::Any) {
            a.ta = Ta::Kind(1);
            a.num = true;
        }
    } else if mode == CopyMode::Ints {
        for a in arrs.iter_mut().filter(|a| a.ta == Ta::Any) {
            a.ta = Ta::Int;
            a.num = true;
        }
    }
    // `length` / `byteLength` of an array or DataView kept in locals, with the caches that must say the getter is the built-in one
    let mut len_sites: Vec<(usize, u32)> = Vec::new();
    let mut blen_sites: Vec<(usize, u32)> = Vec::new();
    for i in l.set.clone().into_iter().flat_map(|b| &f.blocks[b as usize].insts) {
        if let LOp::Opt(OOp::GetM(n, o, s)) = &i.op
            && !l.pushes
        {
            match strs.list[*s as usize].as_str() {
                "length" => {
                    if let Some(k) = l.root(*o).and_then(|r| arrs.iter().position(|a| a.root == r && a.ta != Ta::Dv)) {
                        l.lens.insert(i.dst, k);
                        len_sites.push((k, *n));
                    }
                }
                "byteLength" => {
                    if let Some(k) = l.root(*o).and_then(|r| arrs.iter().position(|a| a.root == r && matches!(a.ta, Ta::Dv | Ta::Kind(0..=2)))) {
                        l.lens.insert(i.dst, k);
                        blen_sites.push((k, *n));
                    }
                }
                _ => {}
            }
        }
    }
    let l: &Loop = l;
    let arr_of = |arrs: &[Arr], v: LVal| l.root(v).and_then(|r| arrs.iter().position(|a| a.root == r));
    for &b in &l.set {
        for i in &f.blocks[b as usize].insts {
            let Some((a, _)) = access(&i.op) else { continue };
            let Some(k) = arr_of(&arrs, a) else { continue };
            let always = l.always.contains(&b);
            arrs[k].always |= always;
            if let Some(x) = stored(&i.op) {
                arrs[k].mark |= always && l.is_imm(x);
                arrs[k].frozen |= matches!(i.op, LOp::SetElemV(..));
            } else if matches!(i.op, LOp::Opt(OOp::ArrGetIN(..) | OOp::ArrGetDN(..))) {
                arrs[k].num = true;
            }
        }
    }
    // an array is one of numbers also when its elements are used as numbers or stored into an array of numbers
    let mut more: Vec<LVal> = Vec::new();
    let num_use = loop {
        let u = l.num_uses(&more);
        let n = (arrs.iter().filter(|a| a.num).count(), more.len());
        for i in l.set.iter().flat_map(|&b| &f.blocks[b as usize].insts) {
            if let Some((a, _)) = access(&i.op)
                && let Some(k) = arr_of(&arrs, a)
            {
                match stored(&i.op) {
                    None => arrs[k].num |= u.contains(&i.dst),
                    Some(x) if arrs[k].num && f.tys[x as usize] == LTy::V && !more.contains(&x) => more.push(x),
                    _ => {}
                }
            }
        }
        if n == (arrs.iter().filter(|a| a.num).count(), more.len()) {
            break u;
        }
    };
    // the tagged values that are numbers: first as if the arrays read as numbers stay arrays of numbers. An array that other
    // values are stored into is not one; the entry checks that it is none of the others (`apart`). Not possible when it is not
    // the same array on every iteration: then no array is one of numbers.
    let mut apart: Vec<Root> = Vec::new();
    // header parameters: also those every turn computes with (integer arrays: any turn)
    let turns: Vec<u32> = if ints { l.set.clone() } else { l.always.iter().copied().collect() };
    for i in turns.iter().flat_map(|&b| &f.blocks[b as usize].insts) {
        match &i.op {
            LOp::VAdd(a, b) | LOp::VCmp(BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b) => more.extend([*a, *b]),
            LOp::VCmp(_, a, b) if ints => more.extend([*a, *b]),
            LOp::ToNumV(a) | LOp::ToNumMixV(a) => more.push(*a),
            LOp::Rt(n, xs) if rt_num(n).is_some() => more.extend(xs),
            _ => {}
        }
    }
    let num_use: FxHashSet<LVal> = num_use.union(&l.num_uses(&more)).copied().collect();
    let tagged = loop {
        let tagged = l.numbers(&arrs, &num_use);
        let mut again = false;
        for (a, _) in l.stores.iter().filter(|(_, v)| !l.is_num(*v) && !tagged.contains(&l.canon(*v))) {
            match l.root(*a) {
                // (a store into a typed array: of a number, or the ordinary copy's)
                Some(r) if arrs.iter().any(|x| x.root == r && x.typed()) => {}
                Some(r) => {
                    for x in arrs.iter_mut().filter(|x| x.num && x.root == r && !x.typed()) {
                        x.num = false;
                        again = true;
                    }
                    if !apart.contains(&r) {
                        apart.push(r);
                    }
                }
                None => {
                    for x in arrs.iter_mut().filter(|x| x.num && !x.typed()) {
                        x.num = false;
                        again = true;
                    }
                }
            }
        }
        if !again {
            break tagged;
        }
    };
    let all_defs: FxHashMap<LVal, &LOp> = f.blocks.iter().flat_map(|b| b.insts.iter()).map(|i| (i.dst, &i.op)).collect();
    if ints {
        for a in &mut arrs {
            if let Root::Val(r) = a.root && a.ta == Ta::No && a.num {
                a.table = integer_table(f, h, r, &all_defs);
            }
        }
    }
    let mut sh = l.shadows(&arrs, &tagged);
    let (sh_bits, mut sh_small) = l.bit_shadows(&arrs, &tagged, &sh, ints);
    sh.extend(sh_bits.iter().copied());
    let mut counter = false;
    if mode == CopyMode::Gen && sh.is_empty() && let Some(values) = l.tagged_counter(&tagged, sw) {
        sh.extend(values);
        counter = true;
    }
    if let CopyMode::Interval(i) = mode {
        // The quotient can be fractional. Leave it to sunk() and Live,
        // which reconstruct it by dividing the exact numerator on exit.
        sh.extend([i.lo, i.hi, i.sum, i.mid, i.key, i.next]);
        sh.extend(i.join);
        sh_small.extend([i.lo, i.hi]);
    }
    let sunk = l.sunk(&arrs, &sh, sw);
    let live = Live::new(f, &sunk);
    // the values that exist only as shadows in the copy (`sunk`), made where control leaves it: `x<h>_<n>` stubs
    let mk = |vs: &[LVal]| -> String { vs.iter().map(|v| { let j = l.jof(&sh, *v).map(|a| format!("(double)J{g}_{a}")).or_else(|| l.div(*v).map(|(a, k)| format!("(double)J{g}_{} / {k}", l.jof(&sh, a).unwrap()))).unwrap(); format!("{} = {}; ", fr.v(*v), if f.tys[*v as usize] == LTy::V { format!("tsn2_numr({j})") } else { j }) }).collect() };
    let mut stubs: Vec<(String, String)> = Vec::new();
    let mut out = |target: String, b: u32, j: usize| -> String {
        let vs = live.at(f, b, j);
        if vs.is_empty() {
            return target;
        }
        let code = format!("{}goto {target};", mk(&vs));
        let n = stubs.iter().position(|s| s.1 == code).unwrap_or_else(|| {
            stubs.push((format!("x{g}_{}", stubs.len()), code));
            stubs.len() - 1
        });
        stubs[n].0.clone()
    };
    // values read as numbers that never change: tested once
    let mut nums: Vec<Root> = Vec::new();
    for &b in l.set.iter().filter(|b| ints || l.always.contains(b)) {
        for i in &f.blocks[b as usize].insts {
            let xs: Vec<LVal> = match &i.op {
                LOp::Opt(OOp::ToNumPrim(a)) | LOp::ToNumV(a) | LOp::ToNumMixV(a) => vec![*a],
                LOp::VAdd(a, b) | LOp::VCmp(BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b) => vec![*a, *b],
                LOp::Rt(n, xs) if rt_num(n).is_some() => xs.clone(),
                _ => vec![],
            };
            for r in xs.into_iter().filter(|x| f.tys[*x as usize] == LTy::V && !l.is_num(*x)).filter_map(|x| l.root(x)) {
                if !nums.contains(&r) {
                    nums.push(r);
                }
            }
        }
    }
    // ---- one induction variable's range
    // Field specialization only hoists metadata. Keep every element bound
    // check and its precise side exit, including a miss after an earlier store.
    let range = if l.hoist_fields { None } else { l.range(&arrs) };
    // a 32-bit induction variable is counted in 64 bits (`I<h>`): gcc sees that the index does not wrap, and can vectorize
    let wide = range.as_ref().map(|r| r.0).filter(|v| f.tys[*v as usize] == LTy::I32);
    let ivar = |v: LVal| if wide == Some(v) { format!("I{g}") } else { format!("(int64_t){}", fr.v(v)) };
    // the header's own test `i < n` (n unchanged): part of the limit
    let hb = &f.blocks[h as usize];
    let mut test: Option<(String, u32, &Vec<LVal>)> = None;
    if let (Some((iv, _)), LTerm::Branch(c, t, ta, e, _)) = (&range, &hb.term)
        && l.set.contains(t)
        && !l.set.contains(e)
        && let Some(LOp::Opt(OOp::IntCmp(op @ (BinOp::Lt | BinOp::Le), x, y))) = l.defs.get(c)
        && l.lin(*x) == (*iv, 0)
    {
        // n at the entry: through conversions of something unchanged
        let mut y = l.canon(*y);
        while let Some(LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, LTy::I32 | LTy::I64, a))) = l.defs.get(&y) {
            y = l.canon(*a);
        }
        let n = match l.defs.get(&y) {
            Some(LOp::Opt(OOp::ArrLen(a))) if !l.pushes => l.root(*a).map(|r| format!("(int64_t)TSN2_PARR({})->len", rx(&r))),
            Some(LOp::Opt(OOp::TaLen(a))) => l.root(*a).map(|r| format!("(int64_t)tsn2_ta({})->len", rx(&r))),
            _ => l.konst(y).map(|k| k.to_string()).or_else(|| l.root(y).map(|r| format!("(int64_t){}", rx(&r)))),
        };
        if let Some(n) = n {
            test = Some((format!("{n}{}", if *op == BinOp::Le { " + 1" } else { "" }), *t, ta));
        }
    }
    // ---- the entry
    let o = &mut String::new();
    let _ = writeln!(o, "{entry}:;");
    // Check once per entry, including re-entry after an ordinary turn.
    // The next copy still has the unrestricted remainder and no new tests.
    let reduced = if mode == CopyMode::Ints && !l.hoist_fields && l.inner.is_empty()
        && !l.set.iter().any(|&b| sw.has(b))
    {
        reduced_sums(l, &arrs, &sh)
    } else {
        Vec::new()
    };
    p.reduces_remainder |= !reduced.is_empty();
    for &(_, q, d) in &reduced {
        let x = fr.v(q);
        let _ = writeln!(o, "  if (__builtin_expect(!({x} >= 0.0 && {x} < {d}.0 && (double)(uint32_t){x} == {x}), 0)) goto {miss};");
    }
    if let CopyMode::Interval(Interval { lo, hi, .. }) = mode {
        // Avoid setting up an empty search. The ordinary header still runs
        // with the original values, including any observable coercions.
        let mut bound = |v: LVal| {
            let x = fr.v(v);
            if f.tys[v as usize] == LTy::V {
                let _ = writeln!(o, "  if (!tsn2_isnum({x})) goto b{h};");
                format!("tsn2_d({x})")
            } else {
                x.to_string()
            }
        };
        let (x, y) = (bound(lo), bound(hi));
        let _ = writeln!(o, "  if (!({x} < {y})) goto b{h};");
        // Check the two shadows before acquiring the array view so a
        // fractional bound can go straight to the general copy.
        for (v, d) in [(lo, x), (hi, y)] {
            let _ = writeln!(o, "  if (__builtin_expect(!tsn2p_shadow_of({d}, &J{g}_{v}) || (uint64_t)J{g}_{v} > UINT32_MAX, 0)) goto {miss};");
        }
    }
    // Test a pure counter header before building the array views. On an
    // empty turn the original values (including -0) are still live. Neither
    // edge needs copies, and the ordinary exit needs no shadow recovery.
    let first_read = if counter && range.is_none()
        && let LTerm::Branch(c, t, yes, e, no) = &hb.term
        && yes.is_empty() && no.is_empty()
        && let [LInst { dst, op: LOp::VCmp(BinOp::Lt, i, end), .. }] = hb.insts.as_slice()
        && dst == c && nums.contains(&Root::Val(*end))
        && let Some(LInst { op: LOp::GetElemV(a, k), .. }) = f.blocks[*t as usize].insts.first()
        && k == i && arr_of(&arrs, *a).is_some()
    {
        let (x, y, d) = (fr.v(*i), fr.v(*end), fr.v(*c));
        let _ = writeln!(o, "  if (__builtin_expect(!tsn2_isnum({y}) || !tsn2_isnum({x}), 0)) goto {miss};");
        let _ = writeln!(o, "  {d} = tsn2_d({x}) < tsn2_d({y});\n  if (!{d}) goto {};", p.lab(*e));
        Some((*i, *end, *t))
    } else {
        None
    };
    // A view or conversion miss after a true test can resume at the
    // ordinary body. All values are still in their original representation.
    let miss = if let Some((_, _, t)) = first_read { p.lab(t) } else { miss };
    let tested = |v| first_read.is_some_and(|(i, end, _)| v == i || v == end);
    if l.hoist_fields {
        // Even on a zero-trip loop, only inspect own inline data slots.
        let _ = writeln!(o, "  if (!tsn2_isobj(this_)) goto {miss};");
        let _ = writeln!(o, "  {{ const TsnHC2 *h_ = tsn2_o(this_)->hc; if (h_->kind != TSN2_K_PLAIN || (h_->oflags & (TSN2_HC_DICT | TSN2_HC_PROTO)) || h_->nkeys > h_->cap) goto {miss};");
        for a in &arrs {
            let Root::ThisField { slot, key } = a.root else { unreachable!() };
            let name = kname(&strs.list[key as usize]);
            let x = rx(&a.root);
            let _ = writeln!(p.decls, "  TsnV {x};");
            let _ = writeln!(o, "    if (h_->nkeys <= {slot} || h_->keys[{slot}] != {name} || (tsn2_hc_attr(h_, {slot}) & (TSN2_A_ACC | TSN2_A_WATCH))) goto {miss}; {x} = tsn2_o(this_)->s[{slot}];");
        }
        let _ = writeln!(o, "  }}");
    }
    for (k, a) in arrs.iter().enumerate() {
        let _ = writeln!(p.decls, "  TsnV *E{g}_{k}; uint32_t N{g}_{k};");
        if let Some(xs) = &a.table {
            let list = xs.iter().map(i32::to_string).collect::<Vec<_>>().join(", ");
            let _ = writeln!(o, "  static const int32_t table{g}_{k}[] = {{ {list} }}; N{g}_{k} = {};", xs.len());
            continue;
        }
        let x = rx(&a.root);
        let mark = if a.mark { " tsn2_arr_mark_nn(A_);" } else { "" };
        let num = format!("{}{}", if a.frozen { " || (A_->hc->oflags & TSN2_HC_INTEG)" } else { "" }, if a.num { " || !tsn2_arr_allnum(A_)" } else { "" });
        let arr = format!("{{ TsnArr2 *A_ = (TsnArr2 *)tsn2_o({x}); if (__builtin_expect(!tsn2_arr_tagged(A_){num}, 0)) goto {miss};{mark} E{g}_{k} = tsn2_arr_buf(A_); N{g}_{k} = A_->len; }}");
        let len: String = len_sites.iter().filter(|s| s.0 == k).map(|(_, n)| format!(" || !tsn2p_talen_hit({x}, pic{})", site(f, *n))).collect();
        let blen: String = blen_sites.iter().filter(|s| s.0 == k).map(|(_, n)| format!(" || !tsn2p_blen_hit({x}, pic{})", site(f, *n))).collect();
        // An empty (possibly detached) view has no accessible element. Don't form a pointer from a null buffer.
        let ta = format!("TsnTA2 *T_ = tsn2_ta({x}); if (__builtin_expect(T_->len > UINT32_MAX{len}{blen}, 0)) goto {miss}; P{g}_{k} = T_->len ? tsn2_ta_ptr(T_) : NULL; N{g}_{k} = (uint32_t)T_->len;");
        match a.ta {
            Ta::No => {
                let _ = writeln!(o, "  if (__builtin_expect(!tsn2_isarr({x}), 0)) goto {miss};\n  {arr}");
            }
            Ta::Any => {
                let _ = writeln!(p.decls, "  uint8_t *P{g}_{k}; uint32_t K{g}_{k};");
                let _ = writeln!(o, "  if (tsn2_isarr({x})) {{ {arr} K{g}_{k} = TSN2P_ARR; P{g}_{k} = NULL; }}\n  else if (tsn2p_is_num_ta({x})) {{ {ta} K{g}_{k} = T_->ek; E{g}_{k} = NULL; }}\n  else goto {miss};");
            }
            Ta::Int => {
                let _ = writeln!(p.decls, "  uint8_t *P{g}_{k}; uint32_t K{g}_{k};");
                let _ = writeln!(o, "  if (__builtin_expect(!tsn2p_is_int_ta({x}), 0)) goto {miss};\n  {{ {ta} K{g}_{k} = T_->ek; }}");
            }
            Ta::Kind(ek) if l.hoist_fields => {
                let _ = writeln!(p.decls, "  uint8_t *P{g}_{k};");
                field_view(o, &x, &format!("{g}_{k}"), ek, &miss);
            }
            Ta::Kind(ek) => {
                let _ = writeln!(p.decls, "  uint8_t *P{g}_{k};");
                // A skipped optional view need not reject the whole integer copy.
                // With no hoisted length and no unchecked element access, a zero
                // bound makes the first actual use resume at that instruction.
                let optional = mode == CopyMode::Ints && matches!(ek, 7 | 8) && !a.always && len.is_empty() && blen.is_empty();
                if optional {
                    let _ = writeln!(o, "  if (tsn2_nullish({x})) {{ N{g}_{k} = 0; P{g}_{k} = NULL; }} else {{");
                }
                let _ = writeln!(o, "  if (__builtin_expect(!tsn2p_is_ta({x}, {ek}), 0)) goto {miss};\n  {{ {ta} }}");
                if optional {
                    let _ = writeln!(o, "  }}");
                }
            }
            Ta::Dv => {
                let _ = writeln!(p.decls, "  uint8_t *P{g}_{k};");
                let _ = writeln!(o, "  if (__builtin_expect(!tsn2_isdv0({x}), 0)) goto {miss};\n  {{ TsnTA2 *T_ = tsn2_ta({x}); if (__builtin_expect(T_->len > UINT32_MAX{blen}, 0)) goto {miss}; P{g}_{k} = tsn2_ta_ptr(T_); N{g}_{k} = (uint32_t)T_->len; }}");
            }
        }
    }
    for (r, a) in apart.iter().flat_map(|r| arrs.iter().filter(|a| a.num).map(move |a| (r, a))) {
        let _ = writeln!(o, "  if (__builtin_expect({} == {}, 0)) goto {miss};", rx(r), rx(&a.root));
    }
    // Only the method entry has already initialized these integer loads.
    // Re-entry must still validate their ordinary (possibly tagged) values.
    let prefix = if l.hoist_fields { field_entry(p, l, fr, strs, &arrs, &sh) } else { None };
    let checked = |v: &LVal| prefix.as_ref().is_some_and(|reads| reads.contains(v));
    let join = o.len();
    let mut recheck = String::new();
    for r in &nums {
        if matches!(r, Root::Val(v) if tested(*v)) {
            continue;
        }
        let dst = if matches!(r, Root::Val(v) if checked(v)) { &mut recheck } else { &mut *o };
        let _ = writeln!(dst, "  if (__builtin_expect(!tsn2_isnum({}), 0)) goto {miss};", rx(r));
    }
    let interval_bound = |v| matches!(mode, CopyMode::Interval(i) if v == i.lo || v == i.hi);
    for v in hb.params.iter().filter(|v| !tested(**v) && !interval_bound(**v) && tagged.contains(v) && !nums.contains(&Root::Val(**v))) {
        let _ = writeln!(o, "  if (__builtin_expect(!tsn2_isnum({}), 0)) goto {miss};", fr.v(*v));
    }
    // integer shadows (`shadows`)
    fn small_init_val(f: &LFunc, defs: &FxHashMap<LVal, &LOp>, x: LVal, depth: u8) -> bool {
        if depth > 4 {
            return false;
        }
        if f.tys[x as usize] == LTy::I32 {
            return true;
        }
        match defs.get(&x) {
            Some(LOp::ConstF64(c)) => c.is_finite() && *c == c.trunc() && c.abs() <= (1i64 << 40) as f64 && (*c != 0.0 || c.is_sign_positive()),
            Some(LOp::Opt(OOp::Conv(LTy::I32, LTy::F64, _) | OOp::ToI32(..) | OOp::BitBin(..) | OOp::ArrLen(_) | OOp::TaLen(_) | OOp::StrLen(_))) => true,
            Some(LOp::Opt(OOp::MathFn("tsn2p_clz32", _) | OOp::MathFn2("tsn2p_imul", ..))) => true,
            Some(LOp::BoxF64(a)) => small_init_val(f, defs, *a, depth + 1),
            Some(LOp::Opt(OOp::MathFn2("tsn2p_fmin" | "tsn2p_fmax", a, b))) => small_init_val(f, defs, *a, depth + 1) && small_init_val(f, defs, *b, depth + 1),
            _ => false,
        }
    }
    let entry_small = |v: LVal| -> bool {
        if l.inv_load(v) {
            return false;
        }
        if let Some(pi) = hb.params.iter().position(|&p| p == v) {
            let mut saw = false;
            // The ordinary copy also jumps here after a slow iteration. Only a
            // literal self-copy preserves the proof without checking its source.
            for bl in &f.blocks {
                for (t, args) in succ(&bl.term) {
                    if t == h && args[pi] != v {
                        saw = true;
                        if !small_init_val(f, &all_defs, args[pi], 0) {
                            return false;
                        }
                    }
                }
            }
            saw
        } else {
            small_init_val(f, &all_defs, v, 0)
        }
    };
    let mut js: Vec<LVal> = sh.iter().copied().collect();
    js.sort();
    for &v in &js {
        let _ = writeln!(p.decls, "  int64_t J{g}_{v};");
        if interval_bound(v) {
            continue; // already initialized at the interval entry
        }
        if hb.params.contains(&v) || !(l.defs.contains_key(&v) || l.params.contains(&v)) || l.inv_load(v) {
            let o = if checked(&v) { &mut recheck } else { &mut *o };
            let src = if l.inv_load(v) { rx(&l.root(v).unwrap()) } else { fr.v(v).to_string() };
            let d = if f.tys[v as usize] == LTy::V { format!("tsn2_d({src})") } else { src.clone() };
            if !matches!(mode, CopyMode::Interval(_)) && entry_small(v) {
                let _ = writeln!(o, "  J{g}_{v} = (int64_t){d};");
            } else {
                let num = if f.tys[v as usize] == LTy::V && !tagged.contains(&v) && !(l.inv_load(v) && l.root(v).is_some_and(|r| nums.contains(&r))) { format!("!tsn2_isnum({src}) || ") } else { String::new() };
                // The first read checks (uint64_t)i < len <= UINT32_MAX
                // before any arithmetic. Keep the bit-exact conversion.
                let big = if first_read.is_some_and(|(i, ..)| i == v) { String::new() } else { format!(" || tsn2p_jbig(J{g}_{v})") };
                let _ = writeln!(o, "  if (__builtin_expect({num}!tsn2p_shadow_of({d}, &J{g}_{v}){big}, 0)) goto {miss};");
            }
        }
    }
    if let Some((_, _, t)) = first_read {
        let _ = writeln!(o, "  goto f{g}_{t};");
    }
    if prefix.is_some() {
        o.insert_str(join, &format!("{recheck}fe{g}:;\n"));
    }
    if let Some((iv, acc)) = &range {
        let _ = writeln!(p.decls, "  int64_t M{g};");
        let i = fr.v(*iv);
        let lo = acc.iter().map(|x| x.1).min().unwrap();
        let _ = writeln!(o, "  if (__builtin_expect({i} < {}, 0)) goto {miss};", -lo);
        for (j, (n, off)) in acc.iter().enumerate() {
            let e = if *off == 0 { format!("(int64_t)N{g}_{n}") } else { format!("(int64_t)N{g}_{n} - ({off})") };
            if j == 0 {
                let _ = writeln!(o, "  M{g} = {e};");
            } else {
                let _ = writeln!(o, "  if ({e} < M{g}) M{g} = {e};");
            }
        }
        if let Some((n, ..)) = &test {
            let _ = writeln!(o, "  if ({n} < M{g}) M{g} = {n};");
        }
        if wide.is_some() {
            let _ = writeln!(p.decls, "  int64_t I{g};");
            let _ = writeln!(o, "  I{g} = {i};");
        }
    }
    // ---- the copy
    // header parameters that index an array on every turn, or are monotone counters bounded by a guard: no per-turn `tsn2p_jbig`
    let bounded = |d: u32| -> FxHashSet<LVal> {
        let always = l.always_in(d);
        let indexed: FxHashSet<LVal> = always
            .iter()
            .flat_map(|&b| &f.blocks[b as usize].insts)
            .filter_map(|i| access(&i.op))
            .filter(|(a, k)| arr_of(&arrs, *a).is_some() && sh.contains(&l.canon(*k)))
            .map(|(_, k)| l.jlin(k))
            .filter_map(|(v, off)| (off.unsigned_abs() <= 1 << 40).then_some(v))
            .collect();
        let narrow = |x: LVal| l.int_const(x).is_some() || l.lenof(x).is_some();
        let inv_small = |x: LVal| -> bool {
            let x = l.canon(x);
            narrow(x) || (sh.contains(&x) && (l.inv.contains(&x) || l.inv_load(x) || !(l.defs.contains_key(&x) || l.params.contains(&x))))
        };
        // blocks that can reach `d` without passing through `h` (for inner loop `d != h`)
        let in_sub = |target: u32| -> bool {
            if d == h {
                return l.set.contains(&target);
            }
            if !l.set.contains(&target) || target == h {
                return false;
            }
            if target == d {
                return true;
            }
            let mut seen = FxHashSet::default();
            let mut work = vec![target];
            while let Some(x) = work.pop() {
                for (nt, _) in succ(&f.blocks[x as usize].term) {
                    if nt == d {
                        return true;
                    }
                    if nt != h && l.set.contains(&nt) && seen.insert(nt) {
                        work.push(nt);
                    }
                }
            }
            false
        };
        let mut res = FxHashSet::default();
        let incoming: Vec<_> = l.set.iter().flat_map(|&src| succ(&f.blocks[src as usize].term)).filter_map(|(t, args)| (t == d).then_some(args)).collect();
        for (pi, &v) in f.blocks[d as usize].params.iter().enumerate() {
            if !sh.contains(&v) {
                continue;
            }
            // Every incoming value must be independently bounded (including
            // inner-loop initializers) or a small step from this counter.
            let (mut lo, mut hi) = (0, 0);
            let steps = incoming.iter().all(|args| {
                let a = args[pi];
                if inv_small(a) {
                    return true;
                }
                // A direct copy of an outer header shadow is a bounded reset:
                // entry (including slow re-entry) and each visit to h already
                // check or prove its range. Do not follow arithmetic here. An
                // inner step still needs the checked index on every backedge.
                if d != h && indexed.contains(&v) && sh.contains(&a) && hb.params.contains(&a) {
                    return true;
                }
                let (r, off) = l.jlin(a);
                lo = lo.min(off);
                hi = hi.max(off);
                r == v && off.unsigned_abs() <= 1024
            });
            if !steps {
                continue;
            }
            // On a completed turn the checked index v + offset fits in
            // uint32_t. Even after the step, |v| <= 2^32 + 2^40 + 1024.
            if indexed.contains(&v) || (lo == 0 && hi == 0) {
                res.insert(v);
                continue;
            }
            if lo < 0 && hi > 0 {
                continue;
            }
            // Check that some block in `always` exits the loop unless `v` stays bounded on the continuing side.
            let guarded = always.iter().any(|&b| {
                let LTerm::Branch(c, t, _, e, _) = &f.blocks[b as usize].term else { return false };
                let Some(def) = l.defs.get(c) else { return false };
                let Some((op, lhs, rhs)) = l.int_cmp(&sh, def) else { return false };
                let (tin, ein) = (in_sub(*t), in_sub(*e));
                if tin == ein {
                    return false;
                }
                let eff_op = if tin {
                    op
                } else {
                    match op {
                        BinOp::Lt => BinOp::Ge,
                        BinOp::Le => BinOp::Gt,
                        BinOp::Gt => BinOp::Le,
                        BinOp::Ge => BinOp::Lt,
                        _ => return false,
                    }
                };
                let check = |op: BinOp, a: LVal, b: LVal| -> bool {
                    let (ra, oa) = l.jlin(a);
                    if ra != v || !inv_small(b) {
                        return false;
                    }
                    // The next turn can use v before testing it. A length or
                    // small constant leaves room for any allowed step. For a
                    // bound as large as 2^51, the guard must cover the whole
                    // step (a strict integer comparison covers one unit).
                    if hi > 0 {
                        matches!(op, BinOp::Lt | BinOp::Le) && oa >= 0 && (narrow(b) || oa >= hi - i64::from(op == BinOp::Lt))
                    } else {
                        matches!(op, BinOp::Gt | BinOp::Ge) && oa <= 0 && (narrow(b) || oa <= lo + i64::from(op == BinOp::Gt))
                    }
                };
                let flip = |op: BinOp| match op {
                    BinOp::Lt => BinOp::Gt,
                    BinOp::Le => BinOp::Ge,
                    BinOp::Gt => BinOp::Lt,
                    BinOp::Ge => BinOp::Le,
                    x => x,
                };
                check(eff_op, lhs, rhs) || check(flip(eff_op), rhs, lhs)
            });
            if guarded {
                res.insert(v);
            }
        }
        res
    };
    let tails = field_tails(p, l, fr, &arrs, &sh);
    let indexed = if mode == CopyMode::Ints && !l.hoist_fields && !sunk.is_empty() && !l.set.iter().any(|&b| sw.has(b)) {
        index_tails(p, l, fr, strs, &sh, &live, &all_defs)
    } else {
        FxHashSet::default()
    };
    // A guarded index tail returns to ordinary code, often for a call.
    // Avoid rebuilding all the view and shadow guards for an empty turn.
    // No old shadow or view is trusted on this edge, even if several
    // different tails and side exits share the same latch.
    if !indexed.is_empty() && let Some((iv, n)) = counter_limit(l, &all_defs) {
        for &b in &l.set {
            if matches!(f.blocks[b as usize].term, LTerm::Jump(t, _) if t == h) {
                p.last.insert(b, format!("if ({} >= {n}) goto b{h}; ", fr.v(iv)));
            }
        }
    }
    // Keep a checked numeric sum in floating-point form across turns. Otherwise
    // the tagged backedge can make the C compiler round-trip it through a GPR
    // on every add. Require a normal entry and explicit edges to the header.
    let mut sums = Vec::new();
    if first_read.is_none() && !l.hoist_fields && !l.set.iter().any(|&b| sw.has(b)) {
        let back: Vec<_> = l.set.iter()
            .flat_map(|&b| succ(&f.blocks[b as usize].term))
            .filter_map(|(t, args)| (t == h).then_some(args))
            .collect();
        for (n, &q) in hb.params.iter().enumerate() {
            if f.tys[q as usize] != LTy::V || !tagged.contains(&q) || sh.contains(&q) || l.inv.contains(&q) || interval_bound(q) {
                continue;
            }
            if !back.is_empty() && back.iter().all(|args| {
                matches!(l.defs.get(&args[n]), Some(LOp::VAdd(a, b)) if *a == q || *b == q)
            }) {
                // A tagged + is also used to concatenate strings. Only change
                // the copy if a number enters the sum or the loop converts
                // or orders it. This is a cost filter, not a type proof.
                let related = |x: LVal| {
                    let x = l.canon(x);
                    x == q || back.iter().any(|args| args[n] == x)
                };
                let numeric_use = l.defs.values().any(|&op| match op {
                    LOp::ToNumV(x) | LOp::ToNumMixV(x) | LOp::Opt(OOp::ToNumPrim(x)) => related(*x),
                    LOp::VCmp(BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b) => related(*a) || related(*b),
                    _ => false,
                });
                if !numeric_use && !f.blocks.iter().enumerate()
                    .filter(|(i, _)| !l.set.contains(&(*i as u32)))
                    .flat_map(|(_, b)| succ(&b.term))
                    .any(|(t, args)| t == h && matches!(all_defs.get(&args[n]), Some(LOp::BoxF64(_))))
                {
                    continue;
                }
                debug_assert!(!sunk.contains(&q));
                sums.push(q);
                let _ = writeln!(p.decls, "  double D{g}_{q};");
                let _ = writeln!(o, "  D{g}_{q} = tsn2_d({});", fr.v(q));
            }
        }
    }
    let mut texts: Vec<(u32, String)> = Vec::new();
    for &b in &l.set {
        let bl = &f.blocks[b as usize];
        let o = &mut String::new();
        // Restore ordinary values before any header check can exit the copy.
        if b == h {
            for q in &sums {
                let _ = writeln!(o, "  {} = tsn2_numr(D{g}_{q});", fr.v(*q));
            }
        }
        if b == h
            && let Some((iv, _)) = &range
        {
            if wide.is_some() {
                let _ = writeln!(o, "  {} = (int32_t)I{g};", fr.v(*iv));
            }
            let _ = writeln!(o, "  if (__builtin_expect({} >= M{g}, 0)) goto {};", ivar(*iv), out(format!("b{h}"), h, 0));
        }
        if b == h {
            let ok = bounded(b);
            for v in bl.params.iter().filter(|v| sh.contains(v) && !sh_small.contains(v) && !l.inv.contains(v) && !ok.contains(v)) {
                let _ = writeln!(o, "  if (__builtin_expect(tsn2p_jbig(J{g}_{v}), 0)) goto {};", out(format!("b{h}"), h, 0));
            }
        }
        if l.inner.contains(&b) {
            let ok = bounded(b);
            for v in bl.params.iter().filter(|v| sh.contains(v) && !sh_small.contains(v) && !ok.contains(v)) {
                let _ = writeln!(o, "  if (__builtin_expect(tsn2p_jbig(J{g}_{v}), 0)) goto {};", out(p.lab(b), b, 0));
            }
        }
        for (j, i) in bl.insts.iter().enumerate() {
            let jx = |v: LVal| l.jx(&sh, fr, v);
            let known = |v: LVal| l.is_num(v) || tagged.contains(&l.canon(v)) || l.jof(&sh, v).is_some() || l.root(v).is_some_and(|r| nums.contains(&r));
            if let CopyMode::Interval(bounds) = mode && i.dst == bounds.mid {
                let Interval { mid, sum, .. } = bounds;
                let _ = writeln!(o, "  J{g}_{mid} = J{g}_{sum} >> 1;");
                if !sunk.contains(&mid) {
                    let _ = writeln!(o, "  {} = (double)J{g}_{mid};", fr.v(mid));
                }
                continue;
            }
            if l.bit_c(o, &sh, &sunk, fr, i, &known, &mut || {
                p.side.insert((b, j));
                out(format!("s{b}_{j}"), b, j)
            }) {
                continue;
            }
            if sunk.contains(&i.dst) && access(&i.op).is_none() && strcc(&i.op).is_none() {
                l.shadow_c(o, &sh, fr, i);
                continue;
            }
            if let Some((op, a, b)) = l.int_cmp(&sh, &i.op)
                && let (Some(x), Some(y)) = (jx(a), jx(b))
            {
                let _ = writeln!(o, "  {} = {x} {} {y};", fr.v(i.dst), binop_c(op));
                continue;
            }
            if let LOp::VCmp(op @ (BinOp::StrictEq | BinOp::StrictNe), a, b) = &i.op
                && (known(*a) || known(*b))
            {
                let t: String = [a, b].iter().filter(|v| !known(***v)).map(|v| format!("tsn2_isnum({}) && ", fr.v(**v))).collect();
                let _ = writeln!(o, "  {} = {}({t}tsn2_d({}) == tsn2_d({}));", fr.v(i.dst), if *op == BinOp::StrictNe { "!" } else { "" }, fr.v(*a), fr.v(*b));
                continue;
            }
            if l.hoist_fields && let LOp::Opt(OOp::InstGet { .. }) = &i.op {
                // Preserve the SSA value for the ordinary operation on a side exit.
                let _ = writeln!(o, "  {} = {};", fr.v(i.dst), rx(&l.root(i.dst).unwrap()));
                continue;
            }
            if let LOp::F64Bin(BinOp::Mod, x, y) = i.op
                && reduced.iter().any(|&(dst, _, _)| dst == i.dst)
            {
                let (x, y) = (fr.v(x), fr.v(y));
                let _ = writeln!(o, "  {}{} = {x} >= {y} ? {x} - {y} : {x};", exc::pos(f, i), fr.v(i.dst));
                continue;
            }
            if cls(i, strs) == Cls::Plain {
                inst_c(o, f, fr, strs, i, false, false);
                l.shadow_c(o, &sh, fr, i);
                continue;
            }
            if let LOp::Opt(OOp::ToNumPrim(a)) | LOp::ToNumV(a) | LOp::ToNumMixV(a) = &i.op
                && (l.root(*a).is_some_and(|r| nums.contains(&r)) || tagged.contains(&l.canon(*a)))
            {
                let _ = writeln!(o, "  {} = tsn2_d({});", fr.v(i.dst), fr.v(*a));
                l.shadow_c(o, &sh, fr, i);
                continue;
            }
            if let Some(n) = l.lens.get(&i.dst) {
                let _ = writeln!(o, "  {} = tsn2_num(N{g}_{n});", fr.v(i.dst));
                continue;
            }
            // a char code read by the index's integer and giving its own (`shadows`): no double conversion either way
            if let Some((s, k)) = strcc(&i.op)
                && let kx = jx(k).filter(|_| sh.contains(&l.canon(k)) || matches!(l.jleaf(k), Some(Err(_))))
                && (kx.is_some() || sh.contains(&i.dst))
            {
                p.side.insert((b, j));
                let lab = out(format!("s{b}_{j}"), b, j);
                // Spend the extra slice path only on character-indexed lookups.
                // A native integer key may be reboxed for a generic access. Look
                // through that round trip for cost only, keeping all conversions.
                let lookup = l.defs.values().filter_map(|op| access(op)).any(|(_, key)| {
                    let k = match l.jleaf(key) {
                        Some(Err(v)) => v,
                        _ => l.canon(key),
                    };
                    k == i.dst || matches!(l.defs.get(&k),
                        Some(LOp::Opt(OOp::Conv(LTy::F64, LTy::I32 | LTy::I64, v) | OOp::ToI32(LTy::F64, v)))
                            if *v == i.dst)
                });
                let at = match &kx {
                    Some(x) => format!("j_ = {x}; {}", cc_read(None, &lab, lookup)),
                    None => cc_read(Some(&fr.v(k)), &lab, lookup),
                };
                let df = if sunk.contains(&i.dst) { String::new() } else { format!(" {} = (double)c_;", fr.v(i.dst)) };
                let js = if sh.contains(&i.dst) { format!(" J{g}_{} = c_;", i.dst) } else { String::new() };
                let _ = writeln!(o, "  {{ TsnStr2 *s_ = {}({}); int64_t j_; unsigned c_; {at}{df}{js} }}", s1v(), fr.v(s));
                continue;
            }
            p.side.insert((b, j));
            let lab = out(format!("s{b}_{j}"), b, j);
            let mut any_skip: Option<String> = None;
            let x = match access(&i.op) {
                Some((a, k)) => {
                    let n = arr_of(&arrs, a);
                    if let Some(n) = n.filter(|n| arrs[*n].table.is_some()) {
                        let x = format!("table{g}_{n}[{}]", fr.v(k));
                        if sh.contains(&i.dst) {
                            let _ = writeln!(o, "  J{g}_{} = {x};", i.dst);
                        }
                        if !sunk.contains(&i.dst) {
                            let _ = writeln!(o, "  {} = (double){x};", fr.v(i.dst));
                        }
                        continue;
                    }
                    let free = n.is_some_and(|n| range.as_ref().is_some_and(|(iv, acc)| matches!(f.tys[k as usize], LTy::I32 | LTy::I64) && l.lin(k).0 == *iv && l.always.contains(&b) && acc.contains(&(n, l.lin(k).1))));
                    let hoist = n.map(|n| Hoist { id: format!("{g}_{n}"), num: arrs[n].num, mark: arrs[n].mark, ta: arrs[n].ta });
                    let idx = match l.lin(k) {
                        (r, off) if free && wide == Some(r) => Some(if off == 0 { format!("I{g}") } else { format!("(I{g} + ({off}))") }),
                        _ => jx(k).filter(|_| sh.contains(&l.canon(k)) || matches!(l.jleaf(k), Some(Err(_)))),
                    };
                    let at = j;
                    let j = match (stored(&i.op), l.int_elem(&arrs, &i.op)) {
                        (None, true) if sh.contains(&i.dst) => Some(format!("J{g}_{}", i.dst)),
                        (Some(x), true) => jx(x),
                        _ => None,
                    };
                    // (the shadow's test below is the case that is not `int_elem` and has no bound)
                    let any = n.is_some_and(|n| arrs[n].ta == Ta::Any) && stored(&i.op).is_none() && sh.contains(&i.dst) && !l.int_elem(&arrs, &i.op) && !l.elem_bound(&arrs, &i.op).is_some_and(|b| b <= 1 << 32);
                    any_skip = any.then(|| format!("h{g}_{b}_{at}"));
                    elem(l, fr, i, &lab, hoist, free, idx, &tagged, j, sunk.contains(&i.dst), any_skip.clone().map(|s| (format!("J{g}_{}", i.dst), s)))
                }
                None => other(f, fr, strs, i, &lab, &known),
            };
            let _ = writeln!(o, "  {x}");
            if sh.contains(&i.dst) && l.int_elem(&arrs, &i.op) {
                // (`elem`)
            } else if sh.contains(&i.dst) && access(&i.op).is_some() {
                // an element that is used as an integer: that now (or the ordinary copy from the next instruction on)
                let d = if f.tys[i.dst as usize] == LTy::V { format!("tsn2_d({})", fr.v(i.dst)) } else { fr.v(i.dst).to_string() };
                if l.elem_bound(&arrs, &i.op).is_some_and(|b| b <= 1 << 32) {
                    let _ = writeln!(o, "  J{g}_{} = (int64_t){d};", i.dst);
                } else {
                    p.side.insert((b, j + 1));
                    let num = if f.tys[i.dst as usize] == LTy::V && !tagged.contains(&i.dst) { format!("!tsn2_isnum({}) || ", fr.v(i.dst)) } else { String::new() };
                    let _ = writeln!(o, "  if (__builtin_expect({num}!tsn2p_shadow_of({d}, &J{g}_{0}) || tsn2p_jbig(J{g}_{0}), 0)) goto {1};", i.dst, out(format!("s{b}_{}", j + 1), b, j + 1));
                    if let Some(skip) = &any_skip {
                        let _ = writeln!(o, "  {skip}:;");
                    }
                }
            } else {
                l.shadow_c(o, &sh, fr, i);
            }
        }
        // an edge: the copies of the values and of their shadows
        let edge = |p: &Plan, t: u32, a: &[LVal]| {
            if !l.set.contains(&t) {
                let mut vs: Vec<LVal> = a.iter().copied().filter(|x| sunk.contains(x)).chain(live.into[t as usize].iter().copied()).collect();
                vs.sort();
                vs.dedup();
                let target = if indexed.contains(&t) { format!("it{g}_{t}") } else if tails.contains(&t) { format!("ft{g}_{t}") } else { p.lab(t) };
                return format!("{}{}goto {target};", mk(&vs), copies(f, fr, t, a));
            }
            let ps: Vec<(LVal, LVal)> = f.blocks[t as usize].params.iter().copied().zip(a.iter().copied()).filter(|(q, _)| !sunk.contains(q) && wide != Some(*q)).collect();
            let xs: Vec<(LVal, String)> = f.blocks[t as usize].params.iter().zip(a).filter(|(q, _)| sh.contains(q) && !l.inv.contains(q)).map(|(q, x)| (*q, l.jx(&sh, fr, *x).unwrap())).collect();
            let mut s = if ps.is_empty() && xs.is_empty() {
                String::new()
            } else {
                let mut blk = String::from("{ ");
                for (n, (q, x)) in ps.iter().enumerate() {
                    let ty = f.tys[*q as usize];
                    let rhs = if sunk.contains(x) && let Some(j) = l.jof(&sh, *x) {
                        match ty {
                            LTy::F64 => format!("(double)J{g}_{j}"),
                            LTy::V => format!("tsn2_numr((double)J{g}_{j})"),
                            _ => fr.v(*x).to_string(),
                        }
                    } else {
                        fr.v(*x).to_string()
                    };
                    let _ = write!(blk, "{} t{n} = {rhs}; ", cty(ty));
                }
                for (n, (_, x)) in xs.iter().enumerate() {
                    let _ = write!(blk, "int64_t j{n}_ = {x}; ");
                }
                for (n, (q, _)) in ps.iter().enumerate() {
                    if t == h && sums.contains(q) {
                        let _ = write!(blk, "D{g}_{q} = tsn2_d(t{n}); ");
                    } else {
                        let _ = write!(blk, "{} = t{n}; ", fr.v(*q));
                    }
                }
                for (n, (q, _)) in xs.iter().enumerate() {
                    let _ = write!(blk, "J{g}_{q} = j{n}_; ");
                }
                blk.push_str("} ");
                blk
            };
            if let Some(w) = wide.filter(|_| t == h) {
                let off = l.lin(a[hb.params.iter().position(|q| *q == w).unwrap()]).1;
                s = format!("I{g} += {off}; {s}");
            }
            format!("{s}goto f{g}_{t};")
        };
        match &bl.term {
            _ if b == h && test.is_some() => {
                let (_, t, ta) = test.as_ref().unwrap();
                let _ = writeln!(o, "  {}", edge(p, *t, ta));
            }
            LTerm::Jump(t, a) => {
                let _ = writeln!(o, "  {}", edge(p, *t, a));
            }
            LTerm::Branch(..) if sw.has(b) => {
                let _ = writeln!(o, "  {}", sw.term(f, fr, b, &|t, a| edge(p, t, a)));
            }
            LTerm::Branch(c, t, a, e, ea) => {
                let _ = writeln!(o, "  if ({}) {{ {} }} else {{ {} }}", fr.v(*c), edge(p, *t, a), edge(p, *e, ea));
            }
            _ => unreachable!(),
        }
        texts.push((b, std::mem::take(o)));
    }
    l.dispatch(&mut texts, sw);
    for (b, t) in &texts {
        let _ = write!(o, "f{g}_{b}:;\n{t}");
    }
    for (lab, code) in &stubs {
        let _ = writeln!(o, "{lab}:; {code}");
    }
    p.text.push_str(o);
}

/// Which of some values are live where (in the ordinary copy).
struct Live {
    of: FxHashSet<LVal>,
    /// per block, at its start, without its parameters
    into: Vec<std::collections::BTreeSet<LVal>>,
}

impl Live {
    fn new(f: &LFunc, of: &FxHashSet<LVal>) -> Live {
        let mut l = Live { of: of.clone(), into: vec![Default::default(); f.blocks.len()] };
        if of.is_empty() {
            return l;
        }
        loop {
            let mut changed = false;
            for b in (0..f.blocks.len()).rev() {
                let mut s: std::collections::BTreeSet<LVal> = l.at(f, b as u32, 0).into_iter().collect();
                f.blocks[b].params.iter().for_each(|p| {
                    s.remove(p);
                });
                if s != l.into[b] {
                    l.into[b] = s;
                    changed = true;
                }
            }
            if !changed {
                return l;
            }
        }
    }
    /// before instruction `j` of block `b` (its parameters set)
    fn at(&self, f: &LFunc, b: u32, j: usize) -> Vec<LVal> {
        if self.of.is_empty() {
            return vec![];
        }
        let bl = &f.blocks[b as usize];
        let mut s: std::collections::BTreeSet<LVal> = Default::default();
        let go = |s: &mut std::collections::BTreeSet<LVal>, t: u32, a: &[LVal]| {
            s.extend(self.into[t as usize].iter().copied());
            s.extend(a.iter().copied().filter(|x| self.of.contains(x)));
        };
        let exc = |s: &mut std::collections::BTreeSet<LVal>, e: &LExc| {
            if let LExc::To(t, a) = e {
                go(s, *t, a);
            }
        };
        match &bl.term {
            LTerm::Return(v) | LTerm::Throw(v, ..) | LTerm::Branch(v, ..) if self.of.contains(v) => {
                s.insert(*v);
            }
            LTerm::Yield(v, t) | LTerm::Await(v, t) => {
                go(&mut s, *t, &[*v]);
            }
            _ => {}
        }
        if let LTerm::Throw(_, e, _) = &bl.term {
            exc(&mut s, e);
        }
        succ(&bl.term).into_iter().for_each(|(t, a)| go(&mut s, t, a));
        let mut u = Vec::new();
        for i in bl.insts[j.min(bl.insts.len())..].iter().rev() {
            s.remove(&i.dst);
            u.clear();
            emit_gc::uses(f, &i.op, &mut u);
            s.extend(u.iter().map(|x| *x as LVal).filter(|x| self.of.contains(x)));
            exc(&mut s, &i.exc);
        }
        s.into_iter().collect()
    }
}

struct Hoist {
    /// suffix of the locals' names
    id: String,
    num: bool,
    mark: bool,
    ta: Ta,
}

/// The fast form of an element access; `lab`: where its slow path is. `hoist`: the array's locals; `free`: the index is in range (the loop's limit).
/// `int`: in a typed array of integers, the local for the integer read, or the integer to store; `sunk`: only that is wanted.
#[allow(clippy::too_many_arguments)]
/// `any_int`: a read from an array whose kind the entry found out (`Ta::Any`) that starts an integer shadow: the shadow's
/// local and the label behind the shadow's test — an integer typed array's element is read as the integer and skips it.
#[allow(clippy::too_many_arguments)]
fn elem(l: &Loop, fr: &emit_gc::Frame, i: &LInst, lab: &str, hoist: Option<Hoist>, free: bool, shadow: Option<String>, tagged: &FxHashSet<LVal>, int: Option<String>, sunk: bool, any_int: Option<(String, String)>) -> String {
    let op = &i.op;
    let (a, k) = access(op).unwrap();
    let v = |x: LVal| fr.v(x).to_string();
    let no = |c: &str| format!("if (__builtin_expect({c}, 0)) goto {lab}; ");
    let chk = checked(op);
    let mut s = String::from("{ ");
    // the index
    let idx = match l.f.tys[k as usize] {
        _ if shadow.is_some() => shadow.unwrap(),
        LTy::I32 | LTy::I64 => v(k),
        t => {
            s.push_str("int64_t j_; ");
            let d = if t == LTy::V && tagged.contains(&l.canon(k)) {
                format!("tsn2_d({})", v(k))
            } else if t == LTy::V {
                s.push_str(&no(&format!("!tsn2_isnum({})", v(k))));
                format!("tsn2_d({})", v(k))
            } else {
                v(k)
            };
            s.push_str(&no(&format!("!tsn2p_index_of({d}, &j_)")));
            "j_".into()
        }
    };
    let d = v(i.dst);
    if let LOp::Opt(OOp::DvGet { ek, le, le_val, .. }) = op {
        let es: u32 = match *ek { 0 | 1 => 1, 3 | 4 => 2, 5 | 6 | 7 => 4, _ => 8 };
        let le_c = match (*le, *le_val) {
            (Some(2), _) => "true".to_string(),
            (Some(_), _) => "false".to_string(),
            (None, Some(lv)) => format!("tsn2_truthy({})", v(lv)),
            _ => "false".to_string(),
        };
        let dv_rd = |p: &str| {
            if let Some(j) = &int {
                let box_ = if l.f.tys[i.dst as usize] == LTy::V { "tsn2_numr" } else { "" };
                if sunk {
                    format!("{j} = tsn2p_dvli({p}, {idx}, {ek}, {le_c}); ")
                } else if l.f.tys[i.dst as usize] == LTy::I32 {
                    format!("{j} = tsn2p_dvli({p}, {idx}, {ek}, {le_c}); {d} = (int32_t){j}; ")
                } else if l.f.tys[i.dst as usize] == LTy::I64 {
                    format!("{j} = tsn2p_dvli({p}, {idx}, {ek}, {le_c}); {d} = {j}; ")
                } else {
                    format!("{j} = tsn2p_dvli({p}, {idx}, {ek}, {le_c}); {d} = {box_}((double){j}); ")
                }
            } else {
                match l.f.tys[i.dst as usize] {
                    LTy::I32 => format!("{d} = tsn2p_dvli32({p}, {idx}, {ek}, {le_c}); "),
                    LTy::I64 => format!("{d} = tsn2p_dvli({p}, {idx}, {ek}, {le_c}); "),
                    LTy::F64 => format!("{d} = tsn2p_dvld({p}, {idx}, {ek}, {le_c}); "),
                    _ => format!("{d} = tsn2_numr(tsn2p_dvld({p}, {idx}, {ek}, {le_c})); "),
                }
            }
        };
        match &hoist {
            Some(x) if x.ta == Ta::Dv => {
                let p = format!("P{}", x.id);
                let n = format!("N{}", x.id);
                s.push_str(&no(&format!("{n} < {es} || (uint64_t){idx} > {n} - {es}")));
                s.push_str(&dv_rd(&p));
            }
            _ => {
                s.push_str(&no(&format!("!tsn2_isdv0({})", v(a))));
                s.push_str(&format!("TsnTA2 *a_ = tsn2_ta({}); ", v(a)));
                s.push_str(&no(&format!("a_->len < {es} || (uint64_t){idx} > a_->len - {es}")));
                s.push_str(&dv_rd("tsn2_ta_ptr(a_)"));
            }
        }
        s.push('}');
        return s;
    }
    let range = |n: &str| if free { String::new() } else { no(&format!("(uint64_t){idx} >= {n}")) };
    // element `idx` of the typed array at `p` of kind `ek`
    let ta = |p: &str, ek: &str| match stored(op) {
        None if l.f.tys[i.dst as usize] == LTy::F64 => format!("{d} = tsn2p_tald({p}, {idx}, {ek}); "),
        // (TaGet's int32 form, lir_opt.rs IPred::TaI32)
        None if l.f.tys[i.dst as usize] == LTy::I32 => format!("{d} = tsn2p_tali32({p}, {idx}, {ek}); "),
        // (TaGet's integer form, IPred::TaW: an integer kind, in range here)
        None if l.f.tys[i.dst as usize] == LTy::I64 => format!("{d} = tsn2p_tali({p}, {idx}, {ek}); "),
        None => format!("{d} = tsn2_numr(tsn2p_tald({p}, {idx}, {ek})); "),
        Some(x) if l.f.tys[x as usize] == LTy::I64 => format!("tsn2p_tasti({p}, {idx}, {ek}, {}); ", v(x)),
        Some(x) if l.f.tys[x as usize] == LTy::F64 => format!("tsn2p_tast({p}, {idx}, {ek}, {}); ", v(x)),
        Some(x) => format!("{}tsn2p_tast({p}, {idx}, {ek}, tsn2_d({})); ", if l.is_num(x) || tagged.contains(&l.canon(x)) { String::new() } else { no(&format!("!tsn2_isnum({})", v(x))) }, v(x)),
    };
    // of the array of tagged values `e`
    let arr = |e: &str, num: bool, mark: bool| match op {
        LOp::Opt(OOp::ArrGetIN(..) | OOp::ArrGetDN(..)) if num => format!("{d} = tsn2p_bitsd({e}[{idx}]); "),
        op if num && stored(op).is_none() => format!("{d} = {e}[{idx}]; "),
        LOp::Opt(OOp::ArrGetIN(..) | OOp::ArrGetDN(..)) => format!("TsnV t_ = {e}[{idx}]; {}{d} = tsn2_d(t_); ", no("!tsn2_isnum(t_)")),
        op => match stored(op) {
            Some(x) if l.is_num(x) || tagged.contains(&l.canon(x)) || (mark && l.is_imm(x)) => format!("{e}[{idx}] = {}; ", v(x)),
            Some(x) => format!("tsn2_arr_put((TsnArr2 *)tsn2_o({}), (uint32_t){idx}, {}); ", v(a), v(x)),
            None => format!("TsnV t_ = {e}[{idx}]; {}{d} = t_; ", no("t_ == TSN2_HOLE")),
        },
    };
    match &hoist {
        Some(x) => {
            let (e, p) = (format!("E{}", x.id), format!("P{}", x.id));
            // a store at the length of an ordinary array the function made empty (`[]`: one filled by index) is appended
            // in place when the array has room (tsn2p_arr_app), the length local follows; anything else leaves by `lab` as
            // before (other arrays: not worth the code — pi's .text)
            let app = match stored(op) {
                Some(y) if !free && matches!(x.ta, Ta::No | Ta::Any) && l.f.tys[y as usize] == LTy::V && (!x.num || l.is_num(y) || tagged.contains(&l.canon(y))) && app_on() && l.made_arr(a) => Some(y),
                _ => None,
            };
            if let Some(y) = app {
                let n = format!("N{}", x.id);
                let kind = if x.ta == Ta::Any { format!(" || K{} != TSN2P_ARR", x.id) } else { String::new() };
                s.push_str(&format!("if ((uint64_t){idx} >= {n}) {{ if (__builtin_expect((uint64_t){idx} != {n}{kind} || !tsn2p_arr_app({}, {}), 0)) goto {lab}; {n}++; }} else {{ ", v(a), v(y)));
            } else {
                s.push_str(&range(&format!("N{}", x.id)));
            }
            s.push_str(&match x.ta {
                Ta::No => arr(&e, x.num, x.mark),
                Ta::Kind(_) | Ta::Int if int.is_some() => {
                    let ek = if let Ta::Kind(ek) = x.ta { ek.to_string() } else { format!("K{}", x.id) };
                    let j = int.unwrap();
                    let box_ = if l.f.tys[i.dst as usize] == LTy::V { "tsn2_numr" } else { "" };
                    match stored(op) {
                        Some(_) => format!("tsn2p_tasti({p}, {idx}, {ek}, {j}); "),
                        None if sunk => format!("{j} = tsn2p_tali({p}, {idx}, {ek}); "),
                        None if l.f.tys[i.dst as usize] == LTy::I32 => format!("{j} = tsn2p_tali({p}, {idx}, {ek}); {d} = (int32_t){j}; "),
                        None if l.f.tys[i.dst as usize] == LTy::I64 => format!("{j} = tsn2p_tali({p}, {idx}, {ek}); {d} = {j}; "),
                        None => format!("{j} = tsn2p_tali({p}, {idx}, {ek}); {d} = {box_}((double){j}); "),
                    }
                }
                Ta::Kind(ek) => ta(&p, &ek.to_string()),
                Ta::Int => ta(&p, &format!("K{}", x.id)),
                Ta::Dv => unreachable!(),
                Ta::Any if any_int.is_some() && stored(op).is_none() => {
                    let (j, skip) = any_int.unwrap();
                    let box_ = if l.f.tys[i.dst as usize] == LTy::V { "tsn2_numr" } else { "" };
                    format!(
                        "if (K{0} == TSN2P_ARR) {{ {1}}} else if (K{0} <= TSN2_EK_U32) {{ {j} = tsn2p_tali({p}, {idx}, K{0}); {d} = {box_}((double){j}); goto {skip}; }} else {{ {2}}} ",
                        x.id,
                        arr(&e, x.num, x.mark),
                        ta(&p, &format!("K{}", x.id))
                    )
                }
                Ta::Any => format!("if (K{0} == TSN2P_ARR) {{ {1}}} else {{ {2}}} ", x.id, arr(&e, x.num, x.mark), ta(&p, &format!("K{}", x.id))),
            });
            if app.is_some() {
                s.push_str("} ");
            }
        }
        None => {
            let tagged_arr = no(if matches!(op, LOp::SetElemV(..)) { "!tsn2_arr_tagged(a_) || (a_->hc->oflags & TSN2_HC_INTEG)" } else { "!tsn2_arr_tagged(a_)" });
            let in_arr = format!("TsnArr2 *a_ = TSN2_PARR({}); {tagged_arr}{}{}", v(a), range("a_->len"), arr("tsn2_arr_buf(a_)", false, false));
            let in_ta = |ek: &str| format!("TsnTA2 *a_ = tsn2_ta({}); {}{}", v(a), range("a_->len"), ta("tsn2_ta_ptr(a_)", ek));
            match op {
                LOp::Opt(OOp::TaGet(_, _, ek, _) | OOp::TaSet(_, _, _, ek)) => s.push_str(&format!("{}{}", no(&format!("!tsn2p_is_ta({}, {ek})", v(a))), in_ta(&ek.to_string()))),
                LOp::GetElemV(..) | LOp::SetElemV(..) => s.push_str(&format!("if (tsn2_isarr({0})) {{ {in_arr}}} else {{ {1}{2}}} ", v(a), no(&format!("!tsn2p_is_num_ta({})", v(a))), in_ta("a_->ek"))),
                _ if chk => s.push_str(&format!("{}{in_arr}", no(&format!("!tsn2_isarr({})", v(a))))),
                _ => s.push_str(&in_arr),
            }
        }
    }
    s.push('}');
    s
}

/// The fast form of the other operations.
fn other(f: &LFunc, fr: &emit_gc::Frame, strs: &Strings, i: &LInst, lab: &str, known: &dyn Fn(LVal) -> bool) -> String {
    let v = |x: &LVal| fr.v(*x).to_string();
    let no = |c: &str| format!("if (__builtin_expect({c}, 0)) goto {lab}; ");
    let d = v(&i.dst);
    // all of them numbers, or the ordinary copy
    let nums = |xs: &[LVal]| {
        let t: Vec<String> = xs.iter().filter(|x| !known(**x)).map(|x| format!("!tsn2_isnum({})", v(x))).collect();
        if t.is_empty() { String::new() } else { no(&t.join(" || ")) }
    };
    let op = match &i.op {
        LOp::ToNumV(a) | LOp::ToNumMixV(a) => return format!("{}{d} = tsn2_d({});", nums(&[*a]), v(a)),
        LOp::VAdd(a, b) => return format!("{}{d} = tsn2_numr(tsn2_d({}) + tsn2_d({}));", nums(&[*a, *b]), v(a), v(b)),
        LOp::VCmp(c @ (BinOp::LooseEq | BinOp::LooseNe), a, b) => {
            // (other values than numbers: here too, when no object is converted)
            let eq = if known(*a) && known(*b) { String::new() } else { format!("if (__builtin_expect(!tsn2_isnum({0}) || !tsn2_isnum({1}), 0)) {{ {2}{d} = {3}tsn2_looseeq_slow({0}, {1}); }} else ", v(a), v(b), no(&format!("tsn2p_eq_converts({}, {})", v(a), v(b))), if *c == BinOp::LooseNe { "!" } else { "" }) };
            return format!("{eq}{d} = tsn2_d({}) {} tsn2_d({});", v(a), binop_c(*c), v(b));
        }
        LOp::VCmp(c, a, b) => return format!("{}{d} = tsn2_d({}) {} tsn2_d({});", nums(&[*a, *b]), v(a), binop_c(*c), v(b)),
        LOp::Rt(n, xs) => {
            let y = xs.get(1).map_or(String::new(), |y| format!("double y_ = tsn2_d({}); ", v(y)));
            return format!("{{ {}double x_ = tsn2_d({}); {y}{d} = tsn2_numr({}); }}", nums(xs), v(&xs[0]), rt_num(n).unwrap());
        }
        LOp::Opt(OOp::GetM(n, o, k)) if strs.list[*k as usize] == "byteLength" => {
            return format!(
                "{{ {1}{d} = tsn2_num((double)tsn2_ta_bytes(tsn2_ta({0}))); }}",
                v(o),
                no(&format!("!tsn2_is_bytes({0}) || !tsn2p_blen_hit({0}, pic{1})", v(o), site(f, *n)))
            );
        }
        LOp::Opt(OOp::GetM(n, o, _)) => {
            // (`length`: anything but a string, an array, a typed array with the built-in getter is the ordinary copy's)
            return format!(
                "if (tsn2_isstr({0})) {d} = tsn2_num(tsn2_s({0})->len); else if (tsn2_isarr({0})) {d} = tsn2_num(((TsnArr2 *)tsn2_o({0}))->len); else {{ {1}{d} = tsn2_num((double)tsn2_ta({0})->len); }}",
                v(o),
                no(&format!("!tsn2_is_bytes({0}) || !tsn2p_talen_hit({0}, pic{1})", v(o), site(f, *n)))
            );
        }
        LOp::GetIC(n, o, k) if strs.list[*k as usize] == "length" => {
            // (tsn2_getlen: strings and arrays never fill the inline cache)
            let ic = format!("ic{}", site(f, *n));
            let slot = format!("{}{d} = *tsn2_slot(tsn2_o({}), {ic}.i);", no(&format!("!tsn2_isobj({0}) || tsn2_o({0})->hc != {ic}.hc", v(o))), v(o));
            return format!(
                "if (tsn2_isstr({0})) {d} = tsn2_num(tsn2_s({0})->len); else if (tsn2_isobj({0}) && tsn2_o({0})->hc->kind == TSN2_K_ARRAY) {d} = tsn2_num(((TsnArr2 *)tsn2_o({0}))->len); else {{ {slot} }}",
                v(o)
            );
        }
        LOp::GetIC(n, o, _) => {
            let ic = format!("ic{}", site(f, *n));
            return format!("{}{d} = *tsn2_slot(tsn2_o({}), {ic}.i);", no(&format!("!tsn2_isobj({0}) || tsn2_o({0})->hc != {ic}.hc", v(o))), v(o));
        }
        LOp::GlobalIC(n, _) => {
            // (the global object's shape the cache saw: else the ordinary copy, which fills it or throws)
            let ic = format!("ic{}", site(f, *n));
            return format!("{}{d} = *tsn2_ic_slot(tsn2_global, &{ic});", no(&format!("{ic}.hc != tsn2_global->hc")));
        }
        LOp::Opt(OOp::CallM(n, o, k, args)) if math_call(&strs.list[*k as usize], args.len()).is_some() => {
            // the receiver's own property, the built-in function, number arguments (the method cache, filled by the ordinary copy)
            let (native, e) = math_call(&strs.list[*k as usize], args.len()).unwrap();
            let y = args.get(1).map_or(String::new(), |y| format!("double y_ = tsn2_d({}); ", v(y)));
            return format!(
                "{{ {}{}double x_ = tsn2_d({}); {y}{d} = tsn2_numr({e}); }}",
                nums(args),
                no(&format!("!(TSN2_OWN_CODE({}, pic{}, {native}))", v(o), site(f, *n))),
                v(&args[0])
            );
        }
        LOp::SetIC(n, o, _, x) => {
            let ic = format!("ic{}", site(f, *n));
            return format!("{{ {}TsnV *s_ = tsn2_slot(tsn2_o({}), {ic}.i); *s_ = {}; {}}}", no(&format!("!tsn2_isobj({0}) || tsn2_o({0})->hc != {ic}.hc", v(o))), v(o), v(x), if fr.needs_wb(*x) { "tsn2_wb(s_); " } else { "" });
        }
        LOp::Opt(op) => op,
        _ => unreachable!(),
    };
    match op {
        OOp::TyChk(t, a, tf) => super::super::lir_typechk::fast(*t, &v(a), *tf, &d, &no),
        OOp::ToNumPrim(a) => format!("{}{d} = tsn2_d({});", no(&format!("!tsn2_isnum({})", v(a))), v(a)),
        OOp::ArrPush(a, x) => format!("{{ TsnArr2 *a_ = TSN2_PARR({}); {}tsn2_arr_append(a_, {}); {d} = a_->len; }}", v(a), no("a_->len >= a_->cap"), v(x)),
        OOp::GetGuard(_, o, _, list) => {
            let mut c = format!("{{ {}TsnObj2 *o_ = tsn2_o({}); ", no(&format!("!tsn2_isobj({})", v(o))), v(o));
            for (n, (sh, slot)) in list.iter().enumerate() {
                if n + 1 == list.len() {
                    c.push_str(&format!("{{ {}{d} = o_->s[{slot}]; }}", no(&format!("o_->hc != v{}", sh.cname()))));
                } else {
                    c.push_str(&format!("if (o_->hc == v{}) {d} = o_->s[{slot}]; else ", sh.cname()));
                }
            }
            c + " }"
        }
        OOp::SetGuard(_, o, _, list, x) => {
            let st_fn = if !fr.needs_wb(*x) || known(*x) { "TSN2_STORE_SLOT_NOWB" } else { "TSN2_STORE_SLOT" };
            let mut c = format!("{{ {}TsnObj2 *o_ = tsn2_o({}); ", no(&format!("!tsn2_isobj({})", v(o))), v(o));
            for (n, (sh, slot)) in list.iter().enumerate() {
                let st = format!("{st_fn}({}, {slot}, o_->hc, {});", v(o), v(x));
                if n + 1 == list.len() {
                    c.push_str(&format!("{{ {}{st} }}", no(&format!("o_->hc != v{}", sh.cname()))));
                } else {
                    c.push_str(&format!("if (o_->hc == v{}) {st} else ", sh.cname()));
                }
            }
            c + " }"
        }
        OOp::InstGet { o, d: c, slot, kind, .. } => {
            let hci = super::super::lir_opt::hci(*c);
            let x = if *kind != 0 { format!("tsn2p_knum(tsn2_o({})->s[{slot}])", v(o)) } else { format!("tsn2_o({})->s[{slot}]", v(o)) };
            format!("{{ {}{d} = {x}; }}", no(&format!("!tsn2_isobj({0}) || tsn2_o({0})->hc != {hci}", v(o))))
        }
        OOp::InstSet { o, d: c, slot, v: x, kind, .. } => {
            let hci = super::super::lir_opt::hci(*c);
            let st_fn = if !fr.needs_wb(*x) || known(*x) { "TSN2_STORE_SLOT_NOWB" } else { "TSN2_STORE_SLOT" };
            let kw = if *kind != 0 && !fr.boxed[*x as usize] && !known(*x) { format!(" if (!tsn2_isnum({})) tsn2_kind_break(tsn2_o({}));", v(x), v(o)) } else { String::new() };
            format!("{{ {}{st_fn}({}, {slot}, {hci}, {});{kw} }}", no(&format!("!tsn2_isobj({0}) || tsn2_o({0})->hc != {hci}", v(o))), v(o), v(x))
        }
        // a flat one-byte string, an index in range
        OOp::StrCharCode(s, k) => {
            format!("{{ TsnStr2 *s_ = {}({}); int64_t j_; unsigned c_; {} {d} = (double)c_; }}", s1v(), v(s), cc_read(Some(&v(k)), &lab, false))
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lir::LBlock;

    #[test]
    fn tail_snapshot_requires_same_source_on_every_edge() {
        let params = &[0, 1];
        let pass = EdgeCopies { params, args: &[0, 3] };
        let swap = EdgeCopies { params, args: &[1, 0] };
        let chain = EdgeCopies { params, args: &[1, 2] };
        assert_eq!(chain.source_after(0), 1);
        assert_eq!(swap.source_after(1), 0);
        assert!(preserves_source(0, [pass].into_iter()));
        assert!(preserves_source(3, [pass, swap, chain].into_iter()));
        assert!(!preserves_source(0, [pass, swap].into_iter()));
        assert!(!preserves_source(0, [chain, pass].into_iter()));
    }

    fn field(o: LVal, k: u32) -> LOp {
        LOp::Opt(OOp::InstGet { site: 0, o, k, d: DeclId(7), slot: 0, proven: true, kind: 0 })
    }

    // One entry argument v0 is a non-receiver. v1 is the loop index, v2 is
    // this, v3 its field, and v4 an integer typed-array load. Test the LIR
    // decision directly, independently of class prediction in the frontend.
    fn field_loop(extra: Vec<LOp>, carry: bool) -> LFunc {
        let ops = [LOp::This, field(2, 0), LOp::Opt(OOp::TaGet(3, 1, 6, 0))];
        let insts: Vec<_> = ops.into_iter().chain(extra).enumerate()
            .map(|(i, op)| LInst { dst: i as u32 + 2, op, exc: LExc::None, src: 0 }).collect();
        let mut tys = vec![LTy::V; insts.len() + 2];
        tys[1] = LTy::I64;
        for i in &insts {
            if matches!(i.op, LOp::Opt(OOp::ConstI32(_) | OOp::Raw(..))) {
                tys[i.dst as usize] = LTy::I32;
            }
        }
        let mut params = vec![1];
        let mut args = vec![1];
        let mut entry = vec![tys.len() as LVal];
        tys.push(LTy::I64);
        if carry {
            let p = tys.len() as LVal;
            tys.push(LTy::V);
            params.push(p);
            args.push(3);
            entry.push(0);
        }
        let init = vec![
            LInst { dst: 0, op: LOp::Param(0), exc: LExc::None, src: 0 },
            LInst { dst: entry[0], op: LOp::Param(1), exc: LExc::None, src: 0 },
        ];
        LFunc {
            blocks: vec![
                LBlock { params: vec![], insts: init, term: LTerm::Jump(1, entry) },
                LBlock { params, insts, term: LTerm::Jump(1, args) },
            ],
            tys, nsites: 1, ncaptures: 0, id: DeclId(1), name: String::new(), nparams: 2,
            is_init: false, once: false, loop_callee: true, kind: FnKind::Method, rest: false,
            rest_local: false, inst_hint: 0, length: 2, ptys: vec![LTy::V, LTy::I64], rty: LTy::V,
            locals: vec![], shapes: vec![], mods: vec![], hint: None, rcon: None, gk: Default::default(), locs: vec![],
        }
    }

    #[test]
    fn integer_copy_hoists_conditional_float_views_only_with_a_guard() {
        use LTy::{Bool, F64, I64, V};
        let mut f = field_loop(vec![], false);
        f.ptys.push(V);
        f.nparams = 3;
        f.tys = vec![V, I64, V, F64, F64, Bool, F64, V];
        let inst = |dst, op| LInst { dst, op, exc: LExc::None, src: 0 };
        f.blocks = vec![
            LBlock { params: vec![], insts: (0..3).map(|v| inst(v, LOp::Param(v))).collect(), term: LTerm::Jump(1, vec![]) },
            LBlock { params: vec![], insts: vec![
                inst(3, LOp::Opt(OOp::TaGet(0, 1, 6, 1))), inst(4, LOp::ConstF64(0.0)),
                inst(5, LOp::F64Cmp(BinOp::Lt, 3, 4)),
            ], term: LTerm::Branch(5, 1, vec![], 2, vec![]) },
            LBlock { params: vec![], insts: vec![
                inst(6, LOp::Opt(OOp::TaGet(2, 3, 7, 1))), inst(7, LOp::Opt(OOp::TaSet(2, 3, 6, 7))),
            ], term: LTerm::Jump(1, vec![]) },
        ];
        let emit = |f: &LFunc| plan(f, &emit_gc::frame(f), &Strings::default(), &switch::Switches::new(f)).text;
        let code = emit(&f);
        let (entry, body) = code.split_once("f1i_1:;").unwrap();
        assert!(entry.contains("if (tsn2_nullish(v2)) { N1i_1 = 0; P1i_1 = NULL; } else {"));
        assert!(!entry.contains("tsn2_nullish(v0)"));
        assert!(entry.contains("!tsn2p_is_ta(v2, 7), 0)) goto p1g"));
        assert!(entry.contains("T_->len ? tsn2_ta_ptr(T_) : NULL"));
        assert!(body.contains("tsn2p_tast(P1i_1, J1i_3, 7,"));
        assert!(body.contains(">= N1i_1"));
        f.blocks[1].insts[0].op = LOp::Opt(OOp::TaGet(0, 1, 8, 1));
        assert!(!emit(&f).contains("f1i_1:;")); // no integer array
    }

    #[test]
    fn bounded_remainders_use_checked_loads_and_every_back_edge() {
        use LTy::{Bool, F64, I64, V};
        let mut f = field_loop(vec![], false);
        f.tys = vec![V, I64, F64, F64, F64, F64, F64, F64, F64, F64, F64, Bool];
        let inst = |dst, op| LInst { dst, op, exc: LExc::None, src: 0 };
        f.blocks = vec![
            LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0)), inst(1, LOp::Param(1)), inst(2, LOp::ConstF64(0.0))],
                term: LTerm::Jump(1, vec![2, 2]) },
            LBlock { params: vec![3, 4], insts: vec![
                inst(5, LOp::Opt(OOp::TaGet(0, 1, 1, 1))), inst(6, LOp::ConstF64(255.0)),
                inst(7, LOp::F64Bin(BinOp::Add, 5, 3)), inst(8, LOp::F64Bin(BinOp::Mod, 7, 6)),
                inst(9, LOp::F64Bin(BinOp::Add, 4, 8)), inst(10, LOp::F64Bin(BinOp::Mod, 9, 6)),
                inst(11, LOp::F64Cmp(BinOp::Lt, 8, 10)),
            ], term: LTerm::Branch(11, 1, vec![8, 10], 1, vec![8, 10]) },
        ];
        let emit = |f: &LFunc| plan(f, &emit_gc::frame(f), &Strings::default(), &switch::Switches::new(f)).text;
        let code = emit(&f);
        assert!(plan(&f, &emit_gc::frame(&f), &Strings::default(), &switch::Switches::new(&f)).reduces_remainder);
        for x in ["v3", "v4"] {
            let check = format!("{x} >= 0.0 && {x} < 255.0 && (double)(uint32_t){x} == {x}");
            assert!(code.find(&check).unwrap() < code.find("f1i_1:;").unwrap());
            assert_eq!(code.matches(&check).count(), 1);
        }
        assert!(code.contains("v8 = v7 >= v6 ? v7 - v6 : v7;"));
        assert!(code.contains("v10 = v9 >= v6 ? v9 - v6 : v9;"));
        assert!(code.contains("v8 = tsn2p_fmod(v7, v6);")); // general copy
        for op in [LOp::ConstF64(254.0), LOp::ConstF64(255.5), LOp::ConstF64(-255.0), LOp::ConstF64(f64::INFINITY)] {
            let mut bad = f.clone();
            bad.blocks[1].insts[1].op = op;
            assert!(!emit(&bad).contains(" ? v7 - v6"));
        }
        for ek in [0, 3, 4, 5, 6, 7, 8] {
            let mut bad = f.clone();
            bad.blocks[1].insts[0].op = LOp::Opt(OOp::TaGet(0, 1, ek, 1));
            assert!(!emit(&bad).contains(" ? v7 - v6"));
        }
        f.blocks[1].term = LTerm::Branch(11, 1, vec![8, 10], 1, vec![7, 10]);
        let bad = emit(&f);
        assert!(!plan(&f, &emit_gc::frame(&f), &Strings::default(), &switch::Switches::new(&f)).reduces_remainder);
        assert!(!bad.contains(" ? v7 - v6") && !bad.contains(" ? v9 - v6"));
    }

    #[test]
    fn sums_restore_tagged_values_at_the_header_and_require_every_back_edge() {
        use LTy::{Bool, V};
        let mut f = field_loop(vec![], false);
        f.ptys[1] = V;
        f.tys = vec![V, V, V, V, Bool, V, V, Bool, V];
        let inst = |dst, op| LInst { dst, op, exc: LExc::None, src: 0 };
        f.blocks = vec![
            LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0)), inst(1, LOp::Param(1))], term: LTerm::Jump(1, vec![0, 1]) },
            LBlock { params: vec![2, 3], insts: vec![inst(4, LOp::VCmp(BinOp::Lt, 2, 3))], term: LTerm::Branch(4, 2, vec![], 3, vec![2]) },
            LBlock { params: vec![], insts: vec![inst(5, LOp::VAdd(2, 3)), inst(6, LOp::VAdd(3, 3)), inst(7, LOp::TruthyV(5))],
                term: LTerm::Branch(7, 1, vec![5, 6], 1, vec![5, 5]) },
            LBlock { params: vec![8], insts: vec![], term: LTerm::Return(8) },
        ];
        let emit = |f: &LFunc| plan(f, &emit_gc::frame(f), &Strings::default(), &switch::Switches::new(f)).text;
        let code = emit(&f);
        assert!(code.find("!tsn2_isnum(v2)").unwrap() < code.find("D1_2 = tsn2_d(v2);").unwrap());
        assert!(code.contains("f1_1:;\n  v2 = tsn2_numr(D1_2);\n  v3 = tsn2_numr(D1_3);"));
        assert!(code.contains("TsnV t0 = v2; v8 = t0; } goto b3;"));
        assert_eq!(code.matches("D1_2 = tsn2_d(t0); D1_3 = tsn2_d(t1);").count(), 2);

        // A tagged + alone can be string concatenation.
        let mut unknown = f.clone();
        unknown.blocks[1].insts[0].op = LOp::VCmp(BinOp::Lt, 0, 1);
        assert!(!emit(&unknown).contains("D1_"));
        unknown.tys.push(LTy::F64);
        unknown.blocks[0].insts.insert(0, inst(9, LOp::ConstF64(0.0)));
        unknown.blocks[0].insts[1].op = LOp::BoxF64(9);
        let init = emit(&unknown);
        assert!(init.contains("D1_2") && !init.contains("D1_3"));

        // Both inputs are still numbers, but the second edge resets v2 independently of its old value.
        f.blocks[2].term = LTerm::Branch(7, 1, vec![5, 6], 1, vec![6, 5]);
        let reset = emit(&f);
        assert!(!reset.contains("D1_2"));
        assert!(reset.contains("v2 = t0; D1_3 = tsn2_d(t1);"));
    }

    #[test]
    fn tagged_index_needs_a_fixed_limit_and_unit_steps_on_both_paths() {
        let mut f = field_loop(vec![], false);
        let inst = |dst, op| LInst { dst, op, exc: LExc::None, src: 0 };
        let step = |v| vec![inst(v, LOp::Rt("tsn2_tonumeric", vec![3])), inst(v + 1, LOp::Rt("tsn2_inc_v", vec![v]))];
        f.ptys = vec![LTy::V; 3];
        f.nparams = 3;
        f.tys = vec![LTy::V; 11];
        f.tys[4] = LTy::Bool;
        f.tys[6] = LTy::Bool;
        f.blocks = vec![
            LBlock { params: vec![], insts: (0..3).map(|p| inst(p, LOp::Param(p))).collect(), term: LTerm::Jump(1, vec![1]) },
            LBlock { params: vec![3], insts: vec![inst(4, LOp::VCmp(BinOp::Lt, 3, 2))], term: LTerm::Branch(4, 2, vec![], 5, vec![]) },
            LBlock { params: vec![], insts: vec![inst(5, LOp::GetElemV(0, 3)), inst(6, LOp::TruthyV(5))], term: LTerm::Branch(6, 3, vec![], 4, vec![]) },
            LBlock { params: vec![], insts: step(7), term: LTerm::Jump(1, vec![8]) },
            LBlock { params: vec![], insts: step(9), term: LTerm::Jump(1, vec![10]) },
            LBlock { params: vec![], insts: vec![], term: LTerm::Return(3) },
        ];
        let emit = |f: &LFunc| plan(f, &emit_gc::frame(f), &Strings::default(), &switch::Switches::new(f)).text;
        let code = emit(&f);
        assert!(!code.contains("J1_2") && code.contains("tsn2p_shadow_of(tsn2_d(v3), &J1_3)") && code.contains("J1_8 = J1_7 + 1") && code.contains("J1_10 = J1_9 + 1"));
        assert!(code.contains("(uint64_t)J1_3 >= N1_0"));
        let early = "v4 = tsn2_d(v3) < tsn2_d(v2);\n  if (!v4) goto b5;";
        assert!(code.find("!tsn2_isnum(v3)").unwrap() < code.find(early).unwrap());
        assert!(code.find("!tsn2_isnum(v2)").unwrap() < code.find(early).unwrap());
        assert!(code.find(early).unwrap() < code.find("tsn2_isarr(v0)").unwrap());
        assert!(code.contains("!tsn2p_shadow_of(tsn2_d(v3), &J1_3), 0)) goto b2;"));
        assert!(code.contains("goto f1_2;\nf1_1:;") && !code.contains("tsn2p_jbig(J1_3)"));

        // An intervening instruction needs the original range check.
        f.tys.push(LTy::Bool);
        f.blocks[2].insts.insert(0, inst(11, LOp::TruthyV(0)));
        let late = emit(&f);
        assert!(late.contains("tsn2p_jbig(J1_3)") && !late.contains(early));
        f.blocks[2].insts.remove(0);
        // The false edge carries the comparison result into the exit.
        f.blocks[5].params.push(11);
        f.blocks[1].term = LTerm::Branch(4, 2, vec![], 5, vec![4]);
        let with_args = emit(&f);
        assert!(with_args.contains("tsn2p_jbig(J1_3)") && !with_args.contains(early));
        f.blocks[1].term = LTerm::Branch(4, 2, vec![], 5, vec![]);
        f.blocks[5].params.clear();
        f.tys.pop();
        f.blocks[4].insts[1].op = LOp::Rt("tsn2_dec_v", vec![9]);
        assert!(!emit(&f).contains("J1_3"));
        f.blocks[4].insts = step(9);
        f.blocks[1].insts[0].op = LOp::VCmp(BinOp::Lt, 3, 3);
        assert!(!emit(&f).contains("J1_3"));

        // An alternative back edge can skip the only bounds check.
        f.blocks[1].insts[0].op = LOp::VCmp(BinOp::Lt, 3, 2);
        f.tys.push(LTy::Bool);
        f.blocks.push(LBlock {
            params: vec![],
            insts: vec![inst(11, LOp::TruthyV(0))],
            term: LTerm::Branch(11, 2, vec![], 4, vec![]),
        });
        f.blocks[1].term = LTerm::Branch(4, 6, vec![], 5, vec![]);
        assert!(!emit(&f).contains("J1_3"));
    }

    #[test]
    fn interval_requires_a_strict_test_and_both_bounds_on_each_update() {
        use LTy::{Bool, F64, V};
        let mut f = field_loop(vec![], false);
        f.tys = vec![V, F64, F64, F64, Bool, F64, F64, F64, F64, V, V, Bool, F64, F64, F64, F64, F64];
        f.ptys[1] = F64;
        let inst = |dst, op| LInst { dst, op, exc: LExc::None, src: 0 };
        f.blocks = vec![
            LBlock { params: vec![], insts: vec![inst(0, LOp::Param(0)), inst(1, LOp::Param(1)), inst(2, LOp::ConstF64(0.0))],
                term: LTerm::Jump(1, vec![2, 1]) },
            LBlock { params: vec![3, 5], insts: vec![inst(4, LOp::F64Cmp(BinOp::Lt, 3, 5))],
                term: LTerm::Branch(4, 2, vec![], 4, vec![]) },
            LBlock { params: vec![], insts: vec![
                inst(6, LOp::F64Bin(BinOp::Add, 3, 5)), inst(7, LOp::ConstF64(2.0)),
                inst(8, LOp::F64Bin(BinOp::Div, 6, 7)), inst(12, LOp::Opt(OOp::MathFn("tsn2p_floor", 8))),
                inst(9, LOp::BoxF64(12)), inst(10, LOp::GetElemV(0, 9)), inst(11, LOp::VCmp(BinOp::Gt, 10, 9)),
                inst(13, LOp::ConstF64(1.0)), inst(14, LOp::F64Bin(BinOp::Add, 12, 13)),
            ], term: LTerm::Branch(11, 3, vec![3, 12], 3, vec![14, 5]) },
            LBlock { params: vec![15, 16], insts: vec![], term: LTerm::Jump(1, vec![15, 16]) },
            LBlock { params: vec![], insts: vec![], term: LTerm::Return(0) },
        ];
        let matches = |f: &LFunc| find(f, &Strings::default())[0].interval(&switch::Switches::new(f)).is_some();
        assert!(matches(&f));
        let code = plan(&f, &emit_gc::frame(&f), &Strings::default(), &switch::Switches::new(&f)).text;
        assert!(code.contains("if (!(v3 < v5)) goto b1;"));
        for bound in [3, 5] {
            assert!(code.contains(&format!("(uint64_t)J1m_{bound} > UINT32_MAX")));
        }
        assert!(code.contains("(uint64_t)J1m_9 >= N1m_0"));
        for (b, j, op) in [
            (1, 0, LOp::F64Cmp(BinOp::Le, 3, 5)),
            (2, 0, LOp::F64Bin(BinOp::Add, 5, 5)),
            (2, 1, LOp::ConstF64(3.0)),
            (2, 3, LOp::Opt(OOp::MathFn("tsn2p_ceil", 8))),
            (2, 7, LOp::ConstF64(2.0)),
        ] {
            let mut bad = f.clone();
            bad.blocks[b].insts[j].op = op;
            assert!(!matches(&bad));
        }
        f.blocks[2].term = LTerm::Branch(11, 3, vec![3, 5], 3, vec![14, 12]);
        assert!(!matches(&f));
    }

    #[test]
    fn last_test_uses_the_updated_signed_counter() {
        let mut f = field_loop(vec![], false);
        f.tys[1] = LTy::I32;
        f.tys[5] = LTy::I32;
        f.ptys[1] = LTy::I32;
        let mut header = vec![];
        let mut push = |ty, op| {
            let dst = f.tys.len() as LVal;
            f.tys.push(ty);
            header.push(LInst { dst, op, exc: LExc::None, src: 0 });
            dst
        };
        let wide = push(LTy::I64, LOp::Opt(OOp::Conv(LTy::I32, LTy::I64, 1)));
        let limit = push(LTy::F64, LOp::ConstF64(i32::MAX as f64));
        let bound = push(LTy::I64, LOp::Opt(OOp::Conv(LTy::F64, LTy::I64, limit)));
        let cond = push(LTy::Bool, LOp::Opt(OOp::IntCmp(BinOp::Lt, wide, bound)));
        let body = std::mem::replace(&mut f.blocks[1], LBlock {
            params: vec![1], insts: header, term: LTerm::Branch(cond, 2, vec![], 3, vec![]),
        });
        f.blocks.push(LBlock { params: vec![], insts: body.insts, term: LTerm::Jump(1, vec![1]) });
        f.blocks.push(LBlock { params: vec![], insts: vec![], term: LTerm::Return(0) });
        let check = |f: &LFunc| {
            let defs = f.blocks.iter().flat_map(|b| &b.insts).map(|i| (i.dst, &i.op)).collect();
            counter_limit(&find(f, &Strings::default())[0], &defs)
        };
        assert_eq!(check(&f), Some((1, i32::MAX)));
        for x in [i32::MAX as f64 + 1.0, -0.0, 0.5, f64::NAN] {
            f.blocks[1].insts[1].op = LOp::ConstF64(x);
            assert_eq!(check(&f), None);
        }
        f.blocks[1].insts[1].op = LOp::ConstF64(i32::MIN as f64);
        assert_eq!(check(&f), Some((1, i32::MIN)));
        f.blocks[1].insts[3].op = LOp::Opt(OOp::IntCmp(BinOp::Le, wide, bound));
        assert_eq!(check(&f), None);
    }

    fn eligible(extra: Vec<LOp>, carry: bool) -> bool {
        let f = field_loop(extra, carry);
        find(&f, &Strings::default()).iter().any(|l| l.hoist_fields)
    }

    #[test]
    fn only_truncating_reads_can_sink_a_fractional_quotient() {
        // v5 is an integer with a shadow. v7 = v5 / 2 also feeds ToI32.
        let sinks = |op, ty| {
            let mut f = field_loop(vec![
                LOp::ToNumV(4), LOp::ConstF64(2.0), LOp::F64Bin(BinOp::Div, 5, 6),
                LOp::Opt(OOp::ToI32(LTy::F64, 7)), op,
            ], false);
            f.tys[5..10].copy_from_slice(&[LTy::F64, LTy::F64, LTy::F64, LTy::I32, ty]);
            let sh = [5].into_iter().collect();
            let loops = find(&f, &Strings::default());
            loops[0].sunk(&[], &sh, &switch::Switches::new(&f)).contains(&7)
        };
        assert!(sinks(LOp::Opt(OOp::ToI32(LTy::F64, 7)), LTy::I32));
        assert!(!sinks(LOp::TruthyF64(7), LTy::Bool));
        assert!(!sinks(LOp::F64Neg(7), LTy::F64));
        for ty in [LTy::I32, LTy::I64] {
            assert!(!sinks(LOp::Opt(OOp::Conv(LTy::F64, ty, 7)), ty));
        }
        for op in [
            OOp::MathFn("fabs", 7), OOp::MathFn("tsn2p_clz32", 7),
            OOp::MathFn2("tsn2p_imul", 7, 6), OOp::MathFn2("tsn2p_imul", 7, 5),
        ] {
            assert!(!sinks(LOp::Opt(op), LTy::F64));
        }
    }

    #[test]
    fn string_pair_requires_a_single_use_chain_and_plain_edges() {
        let mut f = field_loop(vec![], false);
        f.tys = vec![LTy::V, LTy::F64, LTy::V, LTy::F64, LTy::V, LTy::V, LTy::Bool];
        f.ptys[1] = LTy::F64;
        let inst = |dst, op| LInst { dst, op, exc: LExc::None, src: 0 };
        let read = |key| LOp::Opt(OOp::StrFn("tsn2p_strelem", LTy::V, 0, vec![(LTy::F64, key)]));
        let jump = |insts, t| LBlock { params: vec![], insts, term: LTerm::Jump(t, vec![]) };
        // The comparison block precedes the second read in emission order.
        f.blocks = vec![
            jump(vec![inst(0, LOp::Param(0)), inst(1, LOp::Param(1))], 1),
            jump(vec![inst(2, read(1))], 3),
            jump(vec![inst(6, LOp::VCmp(BinOp::StrictNe, 2, 5))], 1),
            jump(vec![inst(3, LOp::ConstF64(0.0)), inst(4, LOp::BoxF64(3)), inst(5, LOp::GetElemV(0, 4))], 2),
        ];
        let plan = Plan::default();
        let pairs = |p: &Plan, f: &LFunc| p.str_pairs(f, &emit_gc::frame(f), &cold::Cold::new(f));
        let code = pairs(&plan, &f);
        assert!(code.after.contains(&6));
        assert!(code.before[&2].contains("v6 = l_ != r_; goto sp6;"));
        assert!(code.before[&2].contains("tsn2p_cu_fast(v0, 0.0)"));
        for side in [(1, 0), (1, 1), (3, 0), (3, 1), (3, 2), (3, 3), (2, 0)] {
            let mut p = Plan::default();
            p.side.insert(side);
            assert!(pairs(&p, &f).before.is_empty());
        }
        let mut header = Plan::default();
        header.headers.insert(3);
        assert!(pairs(&header, &f).before.is_empty());
        let reject = |edit: fn(&mut LFunc)| {
            let mut g = f.clone();
            edit(&mut g);
            assert!(pairs(&plan, &g).before.is_empty());
        };
        reject(|g| g.blocks[1].insts[0].exc = LExc::To(3, vec![]));
        reject(|g| g.blocks[3].insts[2].exc = LExc::To(1, vec![2]));
        reject(|g| g.blocks[2].term = LTerm::Jump(1, vec![4]));
        reject(|g| g.blocks[1].term = LTerm::Jump(3, vec![0]));
        reject(|g| g.blocks[2].term = LTerm::Return(0)); // cold
        reject(|g| g.blocks[3].insts[0].op = LOp::ToNumV(0));
        reject(|g| g.blocks[3].insts[1].exc = LExc::Ret);
        reject(|g| g.blocks[3].insts[2].op = LOp::GetElemV(2, 4));
        reject(|g| g.blocks[2].insts[0].op = LOp::VCmp(BinOp::LooseEq, 2, 5));

        f.blocks[3].insts.remove(1);
        f.blocks[3].insts[1].op = read(3);
        f.blocks[2].insts[0].op = LOp::VCmp(BinOp::StrictEq, 2, 5);
        assert!(pairs(&plan, &f).before[&2].contains("l_ == r_"));
        f.blocks[1].insts.insert(0, inst(4, LOp::BoxF64(1)));
        f.blocks[1].insts[1].op = LOp::GetElemV(0, 4);
        assert!(pairs(&plan, &f).before[&2].contains("tsn2p_cu_fast(v0, tsn2_d(v4))"));
        f.blocks[3].insts = vec![inst(5, LOp::GetElemV(0, 4))];
        assert!(pairs(&plan, &f).before.is_empty());
    }

    #[test]
    fn integer_copy_only_for_same_value_or_same_receiver_field() {
        let eligible = |src: LOp, target| {
            let f = field_loop(vec![
                LOp::This, src, LOp::Opt(OOp::TaGet(6, 1, 6, 0)),
                LOp::Opt(OOp::TaSet(target, 1, 7, 6)),
            ], false);
            let mut text = String::new();
            let hit = Plan::default().ta_copy(&mut text, &f, &emit_gc::frame(&f), 1, 5, &mut None);
            if hit.is_some() && target == 3 {
                assert!(text.contains("v6 == v3"));
            }
            hit.is_some()
        };
        assert!(eligible(field(5, 0), 3));
        assert!(eligible(field(5, 1), 6));
        assert!(!eligible(field(5, 1), 3));
        assert!(!eligible(field(0, 0), 3));
        assert!(!eligible(field(5, 0), 7));
        let mut other = field(5, 0);
        if let LOp::Opt(OOp::InstGet { slot, .. }) = &mut other {
            *slot = 1;
        }
        assert!(!eligible(other, 3));
    }

    #[test]
    fn integer_copy_requires_dead_results_and_no_side_entries() {
        let eligible = |f: &LFunc, side| {
            let mut plan = Plan::default();
            plan.side.insert((1, side));
            plan.ta_copy(&mut String::new(), f, &emit_gc::frame(f), 1, 2, &mut None).is_some()
        };
        let store = |k, ek| LOp::Opt(OOp::TaSet(3, k, 4, ek));
        for ek in 0..=8 {
            let mut f = field_loop(vec![store(1, ek)], false);
            assert_eq!(eligible(&f, 4), ek == 6);
            f.blocks[1].insts[2].op = LOp::Opt(OOp::TaGet(3, 1, ek, 0));
            assert_eq!(eligible(&f, 4), ek <= 6);
        }
        let mut f = field_loop(vec![LOp::Opt(OOp::Conv(LTy::I32, LTy::I64, 0)), store(5, 6)], false);
        f.ptys[0] = LTy::I32;
        f.tys[0] = LTy::I32;
        f.tys[5] = LTy::I64;
        assert!(eligible(&f, 5));
        for j in 2..=4 {
            assert!(!eligible(&f, j));
        }
        for v in 4..=6 {
            f.blocks[1].term = LTerm::Return(v);
            assert!(!eligible(&f, 5));
        }
        f.blocks[1].term = LTerm::Unreachable;
        f.blocks[1].insts[4].exc = LExc::To(1, vec![4]);
        assert!(!eligible(&f, 5));
        f.blocks[1].insts[4].exc = LExc::Ret;
        f.blocks[1].insts[3].op = LOp::Call(3, 3, vec![]);
        assert!(!eligible(&f, 5));
    }

    #[test]
    fn typed_array_fields_require_the_same_receiver_key_and_kind() {
        let read = LOp::Opt(OOp::TaGet(5, 1, 6, 0));
        assert!(eligible(vec![field(2, 0), read.clone()], false));
        for other in [field(0, 0), field(2, 1), field(2, u32::MAX)] {
            assert!(!eligible(vec![other, read.clone()], false));
        }
        assert!(!eligible(vec![LOp::Opt(OOp::TaSet(3, 1, 4, 5))], false));
        assert!(!eligible(vec![LOp::Opt(OOp::TaGet(0, 1, 6, 0))], false));
        assert!(!eligible(vec![], true));
    }

    #[test]
    fn field_entry_requires_proven_reads_and_an_uninterrupted_edge() {
        let entry = |get, ek, extra, exc| {
            let mut f = field_loop(vec![], false);
            for (op, ty) in [(LOp::This, LTy::V), (get, LTy::V), (LOp::Opt(OOp::TaGet(7, 5, ek, 0)), LTy::V), (extra, LTy::V)] {
                let dst = f.tys.len() as LVal;
                f.tys.push(ty);
                f.blocks[0].insts.push(LInst { op, dst, exc: LExc::None, src: 0 });
            }
            f.blocks[0].insts[4].exc = exc;
            let mut strs = Strings::default();
            strs.intern("data");
            strs.intern("other");
            plan(&f, &emit_gc::frame(&f), &strs, &switch::Switches::new(&f))
        };
        let ok = entry(field(6, 0), 6, LOp::This, LExc::Ret);
        assert!(ok.entry.contains("goto fe1i;") && ok.entry.contains("goto s0_4;"));
        assert!(ok.side.contains(&(0, 4)) && ok.text.contains("fe1i:;"));
        assert!(ok.entry.contains(">= N1i_0) v8 = TSN2_UNDEF; else"));
        let mut unchecked = field(6, 0);
        if let LOp::Opt(OOp::InstGet { proven, .. }) = &mut unchecked {
            *proven = false;
        }
        for bad in [
            entry(unchecked, 6, LOp::This, LExc::Ret),
            entry(field(0, 0), 6, LOp::This, LExc::Ret),
            entry(field(6, 1), 6, LOp::This, LExc::Ret),
            entry(field(6, 0), 5, LOp::This, LExc::Ret),
            entry(field(6, 0), 6, LOp::This, LExc::To(1, vec![5])),
            entry(field(6, 0), 6, LOp::Call(0, 6, vec![]), LExc::Ret),
            entry(field(6, 0), 6, LOp::Opt(OOp::TaSet(7, 5, 8, 6)), LExc::Ret),
        ] {
            assert!(bad.entry.is_empty() && !bad.side.contains(&(0, 4)));
        }
    }

    #[test]
    fn field_index_needs_an_exact_shadow_on_the_back_edge() {
        let mut f = field_loop(vec![LOp::ConstF64(0.5)], false);
        f.tys[1] = LTy::F64;
        f.tys[5] = LTy::F64;
        f.tys[6] = LTy::F64;
        f.ptys[1] = LTy::F64;
        assert!(find(&f, &Strings::default())[0].hoist_fields);
        f.blocks[1].term = LTerm::Jump(1, vec![5]);
        assert!(!find(&f, &Strings::default())[0].hoist_fields);
    }

    #[test]
    fn typed_array_fields_reject_opaque_effects() {
        assert!(eligible(vec![LOp::Opt(OOp::ConstI32(1))], false));
        for op in [
            LOp::Opt(OOp::Raw("INT32_C(1)".into(), vec![], true)),
            LOp::Opt(OOp::InstSet { site: 0, o: 2, k: 0, d: DeclId(7), slot: 0, v: 0, proven: true, kind: 0 }),
            LOp::Call(0, 2, vec![]),
        ] {
            assert!(!eligible(vec![op], false));
        }
    }
}
