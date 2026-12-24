//! Fast loops: integer arithmetic where nothing is known of the operands (`(a + b) | 0`, `x ^ y`, `x >>> n` on tagged values).
//!
//! In a fast copy the operands of a bit operation are numbers, its result is an int32. What a bit operation reads — sums of
//! such results, of elements of integer typed arrays, of loop variables that every turn gives such a value — is kept as an
//! integer (a shadow, emit_c_fast.rs), so that the chain needs no conversion to double and back. The bounds are static: no
//! sum passes 2^53 (the integers are exact) when the loop variables are below 2^51. The entry of the loop tests that; every turn
//! does for a variable that may grow past it.
use super::*;

/// the C expression (an int32) of a generic bit operator of the int32s `x`, `y`
pub fn op(n: &str, x: &str, y: &str) -> Option<String> {
    Some(match n {
        "tsn2_band_v" => format!("{x} & {y}"),
        "tsn2_bor_v" => format!("{x} | {y}"),
        "tsn2_bxor_v" => format!("{x} ^ {y}"),
        "tsn2_shl_v" => format!("(int32_t)((uint32_t){x} << ({y} & 31))"),
        "tsn2_shr_v" => format!("{x} >> ({y} & 31)"),
        "tsn2_bitnot_v" => format!("~{x}"),
        _ => return None,
    })
}

/// the C expression of a generic operator that adds, of the integers `x`, `y`
fn sum(n: &str) -> Option<fn(&str, &str) -> String> {
    Some(match n {
        "tsn2_sub_v" => |x, y| format!("{x} - {y}"),
        "tsn2_inc_v" => |x, _| format!("{x} + 1"),
        "tsn2_dec_v" => |x, _| format!("{x} - 1"),
        "tsn2_neg_v" => |x, _| format!("-({x})"),
        "tsn2_tonumeric" => |x, _| x.to_string(),
        _ => return None,
    })
}

fn is_bit(op: &LOp) -> bool {
    matches!(op, LOp::Rt(n, _) if self::op(n, "", "").is_some())
}

/// Integer negation loses the sign of -0. Follow boxing and unboxing to
/// the actual consumers, including uses after a side exit. Conservatively
/// treat passing a value to a block parameter like returning it.
fn sign_sensitive_reads(f: &LFunc) -> FxHashSet<LVal> {
    let mut copies = FxHashMap::default();
    let mut work = exc::reads_where(f, |i| match &i.op {
        LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a) | OOp::Unbox(LTy::F64, a)) => {
            copies.insert(i.dst, *a);
            false
        }
        LOp::TruthyV(_) | LOp::TruthyF64(_) | LOp::F64Cmp(..) | LOp::VCmp(..) | LOp::F64BitNot(_)
        | LOp::Opt(OOp::ToI32(..) | OOp::StrictEqNum(..) | OOp::MathFn("tsn2p_clz32" | "fabs", _) | OOp::MathFn2("tsn2p_imul", ..)) => false,
        op => !is_bit(op),
    });
    let mut sensitive = FxHashSet::default();
    while let Some(v) = work.pop() {
        if sensitive.insert(v) && let Some(&a) = copies.get(&v) {
            work.push(a);
        }
    }
    sensitive
}

/// The fast instruction and the way it reads its operands are selected together.
/// No selection means the ordinary instruction can read every original value.
enum BitOp<'a> {
    Add(LVal, LVal),
    Sum(&'static str, &'a [LVal]),
    Truthy(LVal),
    Bit(&'static str, &'a [LVal]),
    Abs(LVal),
    MinMax(&'static str, LVal, LVal),
    Clz(LVal),
    Imul(LVal, LVal),
    ToI32(LVal),
    Conv(LTy, LVal),
}

#[derive(Clone, Copy)]
enum Read {
    Exact,
    Low32,
    // imul and clz32 may fall back to the ordinary call. Keep the original
    // quotient live even when this copy can use integer division.
    Conditional32,
}

/// what the shadows of loop variables may be
const VAR: i64 = 1 << 51;
/// a sum of integers up to this is exact
const SUM: i64 = 1 << 53;

impl Loop<'_> {
    /// The largest integer an element read by `op` may be; None: not an integer, as far as can be seen.
    pub fn elem_bound(&self, arrs: &[Arr], op: &LOp) -> Option<i64> {
        if stored(op).is_some() {
            return None;
        }
        if let LOp::Opt(OOp::ArrGetIN(r, ..)) = op && arrs.iter().any(|a| a.root == Root::Val(*r) && a.table.is_some()) {
            return Some(1 << 31);
        }
        match (op, self.root(access(op)?.0).and_then(|r| arrs.iter().find(|a| a.root == r)).map(|a| a.ta)) {
            (LOp::Opt(OOp::TaGet(_, _, ek, _)), _) => (*ek <= 6).then_some(1 << 32),
            (LOp::Opt(OOp::DvGet { ek, .. }), _) => (*ek <= 6).then_some(1 << 32),
            (_, Some(Ta::Kind(ek))) => (ek <= 6).then_some(1 << 32),
            (_, Some(Ta::Int)) => Some(1 << 32),
            (_, Some(Ta::Any)) => Some(VAR), // (tested where it is read)
            _ => None,
        }
    }

    /// An access of an integer typed array or integer DataView kept in locals.
    pub fn int_elem(&self, arrs: &[Arr], op: &LOp) -> bool {
        if let LOp::Opt(OOp::DvGet { o, ek, .. }) = op {
            return *ek <= 6 && self.root(*o).and_then(|r| arrs.iter().find(|a| a.root == r)).is_some_and(|a| a.ta == Ta::Dv);
        }
        access(op).and_then(|(a, _)| self.root(a)).and_then(|r| arrs.iter().find(|a| a.root == r)).is_some_and(|a| matches!(a.ta, Ta::Int | Ta::Kind(0..=6)))
    }

    /// x / 2^n: (x, 2^n)
    pub fn div(&self, v: LVal) -> Option<(LVal, i64)> {
        let (a, b) = match self.defs.get(&self.canon(v))? {
            LOp::F64Bin(BinOp::Div, a, b) => (*a, *b),
            LOp::Rt(n, xs) if *n == "tsn2_div_v" => (xs[0], xs[1]),
            LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a) | OOp::Unbox(LTy::F64, a)) => return self.div(*a),
            _ => return None,
        };
        let k = self.num_const(b)?;
        (k.count_ones() == 1 && (2..1 << 31).contains(&k)).then_some((self.canon(a), k))
    }

    fn num_const(&self, v: LVal) -> Option<i64> {
        self.jleaf(v)?.ok()
    }

    /// The arrays nothing is known of that the loop's copy for integer typed arrays, if there is one, takes for such: what is
    /// read from them is only computed with.
    pub fn ints(&self) -> Option<Vec<Root>> {
        let f = self.f;
        let insts = || self.set.iter().flat_map(|&b| &f.blocks[b as usize].insts);
        let main: Vec<Root> = self.arrays(&[]).into_iter().filter(|x| x.ta == Ta::Any).map(|x| x.root).collect();
        let mut ops: Vec<LVal> = Vec::new();
        for i in insts() {
            match &i.op {
                LOp::VCmp(BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b) => ops.extend([*a, *b]),
                LOp::ToNumV(a) | LOp::ToNumMixV(a) => ops.push(*a),
                LOp::Rt(n, xs) if rt_num(n).is_some() => ops.extend(xs),
                _ => {}
            }
        }
        let uses = self.num_uses(&ops);
        let mut all: Vec<Root> = insts().filter(|i| matches!(i.op, LOp::GetElemV(..) | LOp::SetElemV(..) | LOp::Opt(OOp::TaGet(..) | OOp::TaSet(..) | OOp::DvGet { .. }))).filter_map(|i| self.root(access(&i.op)?.0)).collect();
        let known = self.arrays(&all);
        // In an integer copy also guard invariant float views used only on some paths (e.g. after continue).
        // A guard miss takes the general copy. Float views alone don't warrant an integer copy.
        let has_int = known.iter().any(|x| matches!(x.ta, Ta::Kind(0..=6) | Ta::Dv));
        let views = known.iter().filter(|x| matches!(x.ta, Ta::Kind(_) | Ta::Dv)).map(|x| x.root);
        all = known.iter().filter(|x| x.ta == Ta::Any).map(|x| x.root).collect();
        // Some(whether they are certainly numbers): of the elements of `r`
        let numeric = |r: Root| -> Option<bool> {
            // elements, and the parameters they come to
            let mut el: FxHashSet<LVal> = insts().filter(|i| stored(&i.op).is_none() && access(&i.op).is_some_and(|x| self.root(x.0) == Some(r))).map(|i| i.dst).collect();
            loop {
                let n = el.len();
                for (t, args) in self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)).filter(|(t, _)| self.set.contains(t)) {
                    el.extend(f.blocks[t as usize].params.iter().zip(args).filter(|(_, a)| el.contains(a)).map(|(p, _)| *p).collect::<Vec<_>>());
                }
                if el.len() == n {
                    break;
                }
            }
            let mut number = false;
            let mut u = Vec::new();
            for i in insts() {
                if let (Some((a, _)), Some(x)) = (access(&i.op), stored(&i.op)) {
                    number |= self.root(a) == Some(r) && self.is_num(x);
                }
                u.clear();
                emit_gc::uses(f, &i.op, &mut u);
                if !u.iter().any(|x| el.contains(&(*x as LVal))) {
                    continue;
                }
                match &i.op {
                    LOp::VAdd(a, b) => number |= [a, b, &i.dst].iter().any(|x| !el.contains(x) && uses.contains(&self.canon(**x))),
                    LOp::TruthyV(_) | LOp::VIsNullish(_) | LOp::VCmp(BinOp::StrictEq | BinOp::StrictNe | BinOp::LooseEq | BinOp::LooseNe, ..) => {}
                    LOp::VCmp(..) | LOp::ToNumV(_) | LOp::ToNumMixV(_) | LOp::Opt(OOp::ToNumPrim(_)) => number = true,
                    LOp::Rt(n, _) if rt_num(n).is_some() => number = true,
                    op => match access(op) {
                        Some((a, k)) if !el.contains(&a) => number |= el.contains(&k),
                        _ => return None,
                    },
                }
            }
            Some(number)
        };
        let mut number = false;
        for r in &main {
            number |= numeric(*r)?;
        }
        // not used on every turn: a number when used
        let more: Vec<Root> = all.into_iter().filter(|r| !main.contains(r) && numeric(*r) == Some(true)).collect();
        (number || !more.is_empty() || has_int).then(|| main.into_iter().chain(more).chain(views).collect())
    }

    /// The largest an int64 of the copy may be, from constants and 32-bit values.
    fn i64_bound(&self, edges: &FxHashMap<LVal, Vec<LVal>>, v: LVal, depth: u32) -> Option<i64> {
        let v = self.canon(v);
        if self.f.tys[v as usize] == LTy::I32 {
            return Some(1 << 31);
        }
        let x = |a: &LVal| if depth < 12 { self.i64_bound(edges, *a, depth + 1) } else { None };
        if self.params.contains(&v) {
            return edges.get(&v).filter(|_| !self.inv.contains(&v) && !self.headers().contains(&v)).and_then(|xs| xs.iter().map(x).try_fold(0, |n: i64, b| b.map(|b| n.max(b))));
        }
        match self.defs.get(&v)? {
            LOp::Opt(OOp::BitBin(..)) => Some(1 << 32),
            LOp::Opt(OOp::IntBin(BinOp::Add | BinOp::Sub, a, b)) => x(a)?.checked_add(x(b)?),
            LOp::Opt(OOp::IntBin(BinOp::Mul, a, b)) => x(a)?.checked_mul(x(b)?),
            LOp::Opt(OOp::Conv(LTy::I32 | LTy::I64, _, a)) => x(a),
            LOp::Opt(OOp::Conv(_, _, a)) => self.int_const(*a).map(|k| k.abs()),
            _ => None,
        }
    }

    /// the parameters of the copy's loop headers
    fn headers(&self) -> FxHashSet<LVal> {
        self.inner.iter().chain([&self.h]).flat_map(|&b| self.f.blocks[b as usize].params.iter().copied()).collect()
    }

    /// The shadows of what bit operations read (`idx`: those of indices), and the loop variables among them that stay small.
    /// `ints` (the copy for integer arrays): also of what is compared, stored, an index.
    pub fn bit_shadows(&self, arrs: &[Arr], tagged: &FxHashSet<LVal>, idx: &FxHashSet<LVal>, ints: bool) -> (FxHashSet<LVal>, FxHashSet<LVal>) {
        let f = self.f;
        let insts = || self.set.iter().flat_map(|&b| &f.blocks[b as usize].insts);
        let mut seeds: Vec<LVal> = Vec::new();
        let mut pairs: Vec<(LVal, LVal)> = Vec::new(); // (compared)
        // unchanged in the loop: the entry's test (not of a constant)
        let konst: FxHashSet<LVal> = if ints { f.blocks.iter().flat_map(|b| &b.insts).filter(|i| matches!(i.op, LOp::ConstF64(_) | LOp::ConstBool(_) | LOp::ConstUndef | LOp::ConstNull | LOp::ConstStr(_) | LOp::BoxBool(_))).map(|i| i.dst).collect() } else { Default::default() };
        let outside = |v: LVal| ints && (self.inv.contains(&v) || self.inv_load(v) || (!self.params.contains(&v) && !self.defs.contains_key(&v)));
        for i in insts() {
            match &i.op {
                LOp::Opt(OOp::ToI32(LTy::F64, x)) => seeds.extend([self.canon(*x)].into_iter().chain(self.div(*x).map(|x| x.0))),
                LOp::Opt(OOp::Conv(LTy::F64, LTy::I32 | LTy::I64, x)) => seeds.push(self.canon(*x)),
                LOp::Opt(OOp::MathFn("tsn2p_clz32", x)) => seeds.push(self.canon(*x)),
                LOp::Opt(OOp::MathFn2("tsn2p_imul", a, b)) => seeds.extend([self.canon(*a), self.canon(*b)]),
                LOp::Rt(_, xs) if is_bit(&i.op) => seeds.extend(xs.iter().flat_map(|x| [self.canon(*x)].into_iter().chain(self.div(*x).map(|x| x.0)))),
                LOp::VCmp(_, a, b) | LOp::F64Cmp(_, a, b) | LOp::Opt(OOp::StrictEqNum(_, a, b)) if ints => pairs.push((self.canon(*a), self.canon(*b))),
                LOp::TruthyV(a) | LOp::TruthyF64(a) if ints && !outside(self.canon(*a)) => seeds.push(self.canon(*a)),
                op if ints && access(op).is_some() => seeds.extend(stored(op).into_iter().filter(|_| self.int_elem(arrs, op)).chain([access(op).unwrap().1]).filter(|x| matches!(f.tys[*x as usize], LTy::V | LTy::F64)).map(|x| self.canon(x))),
                _ => {}
            }
        }
        if seeds.is_empty() && pairs.is_empty() {
            return Default::default();
        }
        let sign_sensitive = std::cell::LazyCell::new(|| sign_sensitive_reads(f));
        // the candidates, and what each is computed from
        let mut edges: FxHashMap<LVal, Vec<LVal>> = FxHashMap::default();
        for (t, args) in self.set.iter().flat_map(|&b| succ(&f.blocks[b as usize].term)).filter(|(t, _)| self.set.contains(t)) {
            for (p, a) in f.blocks[t as usize].params.iter().zip(args) {
                edges.entry(*p).or_default().push(self.canon(*a));
            }
        }
        let is_tagged = |v: LVal| f.tys[v as usize] == LTy::F64 || (f.tys[v as usize] == LTy::V && tagged.contains(&v));
        let from = |v: LVal| -> Option<Vec<LVal>> {
            if outside(v) {
                return (matches!(f.tys[v as usize], LTy::V | LTy::F64) && !konst.contains(&v)).then(Vec::new);
            }
            if self.params.contains(&v) {
                return ((is_tagged(v) || (ints && f.tys[v as usize] == LTy::V)) && !self.inv.contains(&v)).then(|| edges.get(&v).cloned()).flatten();
            }
            let op = *self.defs.get(&v)?;
            match op {
                LOp::F64Neg(_) | LOp::Rt("tsn2_neg_v", _) if sign_sensitive.contains(&v) => None,
                LOp::Rt(..) if is_bit(op) => Some(vec![]),
                LOp::Opt(OOp::MathFn("tsn2p_clz32", _) | OOp::MathFn2("tsn2p_imul", ..)) => Some(vec![]),
                LOp::Opt(OOp::MathFn("fabs", a)) | LOp::F64Neg(a) => Some(vec![self.canon(*a)]),
                LOp::Opt(OOp::MathFn2("tsn2p_fmin" | "tsn2p_fmax", a, b)) => Some(vec![self.canon(*a), self.canon(*b)]),
                LOp::VAdd(a, b) | LOp::F64Bin(BinOp::Add | BinOp::Sub, a, b) => Some(vec![self.canon(*a), self.canon(*b)]),
                LOp::F64Bin(BinOp::Mul, a, b) if [a, b].iter().any(|x| self.num_const(**x).is_some_and(|k| k > 0)) => Some(vec![self.canon(*a), self.canon(*b)]),
                LOp::Rt(n, xs) if sum(n).is_some() => Some(xs.iter().map(|x| self.canon(*x)).collect()),
                LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a) | OOp::Unbox(LTy::F64, a)) => Some(vec![self.canon(*a)]),
                op => self.elem_bound(arrs, op).map(|_| vec![]),
            }
        };
        let leaf = |v: LVal| -> Option<i64> {
            if self.lenof(v).is_some() {
                return Some(1 << 32);
            }
            Some(match self.jleaf(v)? {
                Ok(k) => k.abs(),
                Err(a) => self.i64_bound(&edges, a, 0).unwrap_or(SUM),
            })
        };
        let mut s: FxHashMap<LVal, Vec<LVal>> = FxHashMap::default();
        let mut work: Vec<LVal> = seeds.iter().copied().chain(pairs.iter().flat_map(|x| [x.0, x.1])).collect();
        while let Some(v) = work.pop() {
            if leaf(v).is_none()
                && !s.contains_key(&v)
                && let Some(x) = from(v)
            {
                work.extend(x.iter().copied());
                s.insert(v, x);
            }
        }
        // without those that do not work out
        const NO: i64 = i64::MAX;
        #[allow(clippy::too_many_arguments)]
        fn bound(l: &Loop, arrs: &[Arr], s: &FxHashMap<LVal, Vec<LVal>>, idx: &FxHashSet<LVal>, heads: &FxHashSet<LVal>, leaf: &dyn Fn(LVal) -> Option<i64>, memo: &mut FxHashMap<LVal, i64>, v: LVal) -> i64 {
            if let Some(b) = leaf(v).or_else(|| memo.get(&v).copied()) {
                return b;
            }
            memo.insert(v, NO); // (a way round without a header: not in natural loops)
            let b = match s.get(&v) {
                None if idx.contains(&v) => 1 << 52,
                None => NO,
                Some(_) if heads.contains(&v) || l.inv.contains(&v) || l.inv_load(v) || !(l.params.contains(&v) || l.defs.contains_key(&v)) => VAR,
                Some(x) if l.params.contains(&v) => x.iter().fold(0, |n, a| n.max(bound(l, arrs, s, idx, heads, leaf, memo, *a))),
                Some(x) => match l.defs[&v] {
                    op if is_bit(op) => 1 << 31,
                    LOp::Opt(OOp::MathFn("tsn2p_clz32", _)) => 32,
                    LOp::Opt(OOp::MathFn2("tsn2p_imul", ..)) => 1 << 31,
                    LOp::Opt(OOp::MathFn("fabs", _)) | LOp::F64Neg(_) => bound(l, arrs, s, idx, heads, leaf, memo, x[0]),
                    LOp::Opt(OOp::MathFn2("tsn2p_fmin" | "tsn2p_fmax", ..)) => x.iter().fold(0i64, |n, a| n.max(bound(l, arrs, s, idx, heads, leaf, memo, *a))),
                    op if access(op).is_some() => l.elem_bound(arrs, op).unwrap_or(NO),
                    LOp::F64Bin(BinOp::Mul, ..) => x.iter().fold(1i64, |n, a| n.saturating_mul(bound(l, arrs, s, idx, heads, leaf, memo, *a))),
                    // (++ and -- add one)
                    op => x.iter().fold(matches!(op, LOp::Rt(n, _) if matches!(*n, "tsn2_inc_v" | "tsn2_dec_v")) as i64, |n, a| n.saturating_add(bound(l, arrs, s, idx, heads, leaf, memo, *a))),
                },
            };
            memo.insert(v, b);
            b
        }
        let heads = self.headers();
        loop {
            let mut memo = FxHashMap::default();
            let gone: Vec<LVal> = s.iter().filter(|(v, x)| x.iter().chain([*v]).any(|a| bound(self, arrs, &s, idx, &heads, &leaf, &mut memo, *a) > SUM)).map(|x| *x.0).collect();
            if gone.is_empty() {
                break;
            }
            gone.iter().for_each(|v| {
                s.remove(v);
            });
        }
        // an element a bit operation reads is converted there
        let elem = |mut v: LVal| loop {
            match self.defs.get(&self.canon(v)) {
                Some(LOp::BoxF64(a) | LOp::ToNumV(a) | LOp::ToNumMixV(a) | LOp::Opt(OOp::ToNumPrim(a) | OOp::Unbox(LTy::F64, a))) => v = *a,
                op => return op.is_some_and(|op| access(op).is_some()),
            }
        };
        // a comparison: of two integers
        for (a, b) in pairs {
            if [a, b].iter().all(|v| s.contains_key(v) || leaf(*v).is_some() || self.lenof(*v).is_some()) {
                seeds.extend([a, b]);
            }
        }
        let mut out: FxHashSet<LVal> = FxHashSet::default();
        let mut work: Vec<LVal> = seeds.into_iter().filter(|v| s.contains_key(v) && (ints || !elem(*v))).collect();
        while let Some(v) = work.pop() {
            if out.insert(v) {
                work.extend(s[&v].iter().copied().filter(|x| s.contains_key(x)));
            }
        }
        let mut memo = FxHashMap::default();
        let small = out.iter().copied().filter(|v| heads.contains(v) && s[v].iter().all(|a| bound(self, arrs, &s, idx, &heads, &leaf, &mut memo, *a) <= VAR)).collect();
        (out, small)
    }

    fn bit_div(&self, sh: &FxHashSet<LVal>, v: LVal) -> Option<(LVal, i64)> {
        self.div(v).filter(|x| self.jof(sh, x.0).is_some())
    }

    fn bit_op<'a>(&self, sh: &FxHashSet<LVal>, i: &'a LInst) -> Option<(BitOp<'a>, Read)> {
        use Read::*;
        let dst = sh.contains(&i.dst);
        let shadow = |v| self.jof(sh, v).is_some();
        let has_j = |v| shadow(v) || self.jleaf(v).is_some() || self.lenof(v).is_some();
        Some(match &i.op {
            LOp::VAdd(a, b) if dst => (BitOp::Add(*a, *b), Exact),
            LOp::Rt(n, xs) if dst && sum(n).is_some() => (BitOp::Sum(n, xs), Exact),
            LOp::TruthyV(x) | LOp::TruthyF64(x) if shadow(*x) => (BitOp::Truthy(*x), Exact),
            LOp::Rt(n, xs) if is_bit(&i.op) => (BitOp::Bit(n, xs), Low32),
            LOp::Opt(OOp::MathFn("fabs", a)) if dst || shadow(*a) => (BitOp::Abs(*a), Exact),
            LOp::Opt(OOp::MathFn2(f @ ("tsn2p_fmin" | "tsn2p_fmax"), a, b)) if dst || (has_j(*a) && has_j(*b) && (shadow(*a) || shadow(*b))) => (BitOp::MinMax(f, *a, *b), Exact),
            LOp::Opt(OOp::MathFn("tsn2p_clz32", a)) if dst || shadow(*a) => (BitOp::Clz(*a), Conditional32),
            LOp::Opt(OOp::MathFn2("tsn2p_imul", a, b)) if dst || shadow(*a) || shadow(*b) => (BitOp::Imul(*a, *b), Conditional32),
            LOp::Opt(OOp::ToI32(LTy::F64, x)) if shadow(*x) || self.bit_div(sh, *x).is_some() || self.jleaf(*x).is_some() => (BitOp::ToI32(*x), Low32),
            LOp::Opt(OOp::Conv(LTy::F64, to @ (LTy::I32 | LTy::I64), x)) if shadow(*x) => (BitOp::Conv(*to, *x), Exact),
            _ => return None,
        })
    }

    /// A use can forgo the original only with an exact shadow, or with an
    /// unconditional low-32-bit read and a shadow of the numerator.
    pub(super) fn bit_reads<'a>(&'a self, sh: &'a FxHashSet<LVal>, i: &LInst) -> impl Fn(LVal) -> bool + 'a {
        let read = self.bit_op(sh, i).map(|(_, read)| read);
        move |v| match read {
            None => false,
            Some(Read::Exact | Read::Conditional32) => self.jof(sh, v).is_some(),
            Some(Read::Low32) => self.jof(sh, v).is_some() || self.bit_div(sh, v).is_some(),
        }
    }

    /// Instruction `i` when it is a bit operation, or an addition that has a shadow; `fails`: the label to go to when an operand
    /// is not a number.
    pub fn bit_c(&self, o: &mut String, sh: &FxHashSet<LVal>, sunk: &FxHashSet<LVal>, fr: &emit_gc::Frame, i: &LInst, known: &dyn Fn(LVal) -> bool, fails: &mut dyn FnMut() -> String) -> bool {
        let h = &self.tag;
        let Some((op_kind, read)) = self.bit_op(sh, i) else { return false };
        let int = |v: LVal| {
            if let Some(x) = self.jx(sh, fr, v) {
                format!("(int32_t)(uint32_t)({x})")
            } else if let Some((a, k)) = self.bit_div(sh, v) {
                format!("(int32_t)(uint32_t)({} / {k})", self.jx(sh, fr, a).unwrap())
            } else {
                match self.f.tys[v as usize] {
                    LTy::I32 => fr.v(v).to_string(),
                    LTy::I64 => format!("(int32_t)(uint32_t){}", fr.v(v)),
                    LTy::F64 => format!("tsn2_toi32({})", fr.v(v)),
                    _ => format!("tsn2_toi32(tsn2_d({}))", fr.v(v)),
                }
            }
        };
        let arg = |v| match read {
            Read::Exact => self.jx(sh, fr, v).unwrap(),
            Read::Low32 | Read::Conditional32 => int(v),
        };
        let e = match op_kind {
            BitOp::Add(a, b) => format!("{} + {}", arg(a), arg(b)),
            BitOp::Sum(n, xs) => sum(n).unwrap()(&arg(xs[0]), &xs.get(1).map_or(String::new(), |y| arg(*y))),
            BitOp::Truthy(x) => {
                let _ = writeln!(o, "  {} = {} != 0;", fr.v(i.dst), arg(x));
                return true;
            }
            BitOp::Bit(n, xs) => {
                debug_assert!(xs.iter().all(|v| !sunk.contains(v) || known(*v)));
                let t: Vec<String> = xs.iter().filter(|x| !known(**x)).map(|x| format!("!tsn2_isnum({})", fr.v(*x))).collect();
                if !t.is_empty() {
                    let _ = writeln!(o, "  if (__builtin_expect({}, 0)) goto {};", t.join(" || "), fails());
                }
                op(n, &arg(xs[0]), &xs.get(1).map_or(String::new(), |y| arg(*y))).unwrap()
            }
            BitOp::Abs(a) => format!("({{ int64_t a_ = {}; a_ < 0 ? -a_ : a_; }})", arg(a)),
            BitOp::MinMax(f, a, b) => {
                let cmp = if f == "tsn2p_fmin" { "<" } else { ">" };
                format!("({{ int64_t a_ = {}, b_ = {}; a_ {cmp} b_ ? a_ : b_; }})", arg(a), arg(b))
            }
            BitOp::Clz(a) => format!("({{ uint32_t u_ = (uint32_t){}; (int64_t)(u_ ? __builtin_clz(u_) : 32); }})", arg(a)),
            BitOp::Imul(a, b) => format!("(int64_t)(int32_t)((uint32_t){} * (uint32_t){})", arg(a), arg(b)),
            BitOp::ToI32(x) => {
                let _ = writeln!(o, "  {} = {};", fr.v(i.dst), arg(x));
                return true;
            }
            BitOp::Conv(to, x) => {
                let cast = if to == LTy::I32 { "(int32_t)" } else { "(int64_t)" };
                let _ = writeln!(o, "  {} = {cast}({});", fr.v(i.dst), arg(x));
                return true;
            }
        };
        let j = if sh.contains(&i.dst) {
            let _ = writeln!(o, "  J{h}_{} = {e};", i.dst);
            format!("J{h}_{}", i.dst)
        } else {
            format!("({e})")
        };
        if !sunk.contains(&i.dst) {
            if self.f.tys[i.dst as usize] == LTy::V {
                let _ = writeln!(o, "  {} = tsn2_numr((double){j});", fr.v(i.dst));
            } else {
                let _ = writeln!(o, "  {} = (double){j};", fr.v(i.dst));
            }
        }
        true
    }
}
