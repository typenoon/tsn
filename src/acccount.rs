//! The access census (TSN_V2_ACC_COUNT=1 at build time; rt/tsn2_acccnt.h, tools/v2-acc.sh): every access by name, by element or
//! to a function value counts where the key was and what answered. The fast copies of loops (emit_c_fast.rs) are not made, so
//! that an access is one place. Never in an ordinary build.
//!
//! The ceiling (TSN_V2_ACC_CEIL=<file>, same LIR): the accesses the file names become what they would be if the compiler knew the
//! answer — a load at a fixed offset, a call of a fixed C function — without any test. Wrong for any other input: it says how
//! much static access could gain at most, and its output is compared with Node's. File lines: `<fn id> <block> <inst> <what> <arg>`.
use super::lir::{LExc, LFunc, LInst, LOp, LTy, LVal, Strings};
use super::lir_opt::OOp;
use rustc_hash::FxHashMap;

pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSN_V2_ACC_COUNT").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The guard count (TSN_V2_GUARD_COUNT=1 at build time; rt/tsn2_assume.h TSN2_GCOUNT): every executed LIR operation that
/// tests something at run time counts in its class (docs/REPORT-v2assume.md): 0 property (hidden class / inline cache), 1 call
/// target, 2 number / type tag, 3 element (kind, bounds), 4 assumption checks of TSN_V2_OPT=assume. The fast copies of loops are
/// not made (as in the census). Never in an ordinary build.
pub fn guard_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSN_V2_GUARD_COUNT").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The guard counter of an instruction (a C statement), or nothing.
pub fn guard(i: &LInst) -> &'static str {
    if !guard_on() {
        return "";
    }
    let k = match &i.op {
        LOp::GetIC(..) | LOp::SetIC(..) | LOp::GlobalIC(..) | LOp::CallMethodIC(..) => 0,
        LOp::Call(..) | LOp::Construct(..) | LOp::CallMethodElem(..) => 1,
        LOp::ToNumV(_) | LOp::ToNumMixV(_) | LOp::TruthyV(_) | LOp::VAdd(..) | LOp::VCmp(..) | LOp::VRel(..) | LOp::VToStr(_) | LOp::VTypeof(_) | LOp::VIsNullish(_) => 2,
        LOp::GetElemV(..) | LOp::SetElemV(..) => 3,
        LOp::Opt(o) => match o {
            OOp::GetGuard(..) | OOp::SetGuard(..) | OOp::GetM(..) | OOp::LoadM(..) | OOp::CallM(..) | OOp::CallMD(..) | OOp::PrivGet(..) | OOp::PrivSet(..) | OOp::MethodChk(..) | OOp::MethodChkN(..) => 0,
            OOp::InstGet { proven: false, .. } | OOp::InstSet { proven: false, .. } | OOp::InstDef { proven: false, .. } => 0,
            OOp::CallMF(..) | OOp::CallMDF(..) | OOp::CallMaybe { .. } | OOp::CallG { .. } => 1,
            OOp::ToI32(LTy::V, _) | OOp::TyChk(..) | OOp::TypeofIs(..) | OOp::ToNumPrim(_) | OOp::StrCharCode(..) | OOp::StrFn(..) | OOp::StrLen(_) | OOp::StrictEqNum(..) => 2,
            OOp::ArrGet(..) | OOp::ArrSet(..) | OOp::ArrGetD(..) | OOp::ArrSetD(..) | OOp::ArrGetV(..) | OOp::ArrSetV(..) | OOp::ArrGetDN(..) | OOp::ArrGetIN(..) | OOp::ArrPush(..) => 3,
            OOp::ArrGetF(..) | OOp::ArrGetFN(..) | OOp::ArrSetF(..) | OOp::ArrPushF(..) | OOp::TaGet(..) | OOp::TaSet(..) | OOp::DvGet { .. } | OOp::ArrLen(_) | OOp::TaLen(_) => 3,
            // (the assumption checks count themselves: TSN2_ASM_CNT)
            _ => return "",
        },
        _ => return "",
    };
    ["  TSN2_GCNT(0);\n", "  TSN2_GCNT(1);\n", "  TSN2_GCNT(2);\n", "  TSN2_GCNT(3);\n"][k]
}

/// The module-init census (TSN_V2_ACC_INIT=1, with TSN_V2_ACC_COUNT=1; rt/tsn2_acccnt.h TSN2_ACCINIT).
pub fn init_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| on() && std::env::var("TSN_V2_ACC_INIT").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The origin census (TSN_V2_ACC_ORIGIN=1, with TSN_V2_ACC_COUNT=1): objects carry the place that made them (rt/tsn2_acccnt.h).
pub fn origin_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| on() && std::env::var("TSN_V2_ACC_ORIGIN").is_ok_and(|v| !v.is_empty() && v != "0"))
}

type Ceil = FxHashMap<(u64, u32, u32), (String, String)>;
fn ceil() -> &'static Ceil {
    static C: std::sync::OnceLock<Ceil> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let Some(t) = std::env::var("TSN_V2_ACC_CEIL").ok().filter(|p| !p.is_empty()).and_then(|p| std::fs::read_to_string(p).ok()) else { return Default::default() };
        t.lines()
            .filter_map(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                Some(((u64::from_str_radix(w.first()?, 16).ok()?, w.get(1)?.parse().ok()?, w.get(2)?.parse().ok()?), (w.get(3)?.to_string(), w.get(4).unwrap_or(&"").to_string())))
            })
            .collect()
    })
}

/// Ceiling: replace the accesses the file names (after all LIR passes: positions are those the census saw).
pub fn ceiling(f: &mut LFunc) {
    let c = ceil();
    if c.is_empty() {
        return;
    }
    let id = f.id.0;
    let env: Vec<Vec<LVal>> = f.blocks.iter().map(|b| b.insts.iter().filter_map(|i| if let LOp::Opt(OOp::Call { env: Some(e), .. }) = &i.op { Some(*e) } else { None }).collect()).collect();
    for (bi, b) in f.blocks.iter_mut().enumerate() {
        for (j, i) in b.insts.iter_mut().enumerate() {
            let Some((what, arg)) = c.get(&(id, bi as u32, j as u32)) else { continue };
            // a GetM that a direct call takes its environment from
            let what = if what == "env" { if env[bi].contains(&i.dst) { "none" } else { continue } } else { what.as_str() };
            let Some((text, xs, nothrow)) = raw(&i.op, what, arg) else { continue };
            i.op = LOp::Opt(OOp::Raw(text, xs, nothrow));
            if nothrow {
                i.exc = LExc::None;
            }
        }
    }
}

/// The C of an access whose answer is known (`$0`, `$1`, ...: its operands).
fn raw(op: &LOp, what: &str, arg: &str) -> Option<(String, Vec<LVal>, bool)> {
    let get = format!("(*(TsnV *)(void *)((char *)tsn2_o($0) + {arg}))");
    let set = format!("({{ TsnV *s_ = (TsnV *)(void *)((char *)tsn2_o($0) + {arg}); TsnV x_ = $1; *s_ = x_; if (tsn2_isheapv(x_)) tsn2_wb(s_); TSN2_UNDEF; }})");
    let call = |from: usize, n: usize| {
        if n == 1 && arg == "tsn2_strp_charcodeat" {
            return "tsn2_numr(tsn2p_charcode($0, tsn2_tonum($1)))".to_string();
        }
        if n == 1 && arg == "tsn2_arr_push" {
            return "tsn2_num((double)tsn2p_arr_push1($0, $1))".to_string();
        }
        let a = if n == 0 { "0, NULL".to_string() } else { format!("{n}, (const TsnV[]){{{}}}", (0..n).map(|k| format!("${}", from + k)).collect::<Vec<_>>().join(", ")) };
        format!("{arg}(NULL, $0, {a})")
    };
    Some(match (what, op) {
        ("slot", LOp::GetIC(_, o, _) | LOp::Opt(OOp::GetM(_, o, _) | OOp::LoadM(_, o, _, _) | OOp::GetGuard(_, o, ..) | OOp::InstGet { o, .. } | OOp::PrivGet(_, o, _))) => (get, vec![*o], true),
        ("slot", LOp::SetIC(_, o, _, v) | LOp::Opt(OOp::SetGuard(_, o, _, _, v) | OOp::InstSet { o, v, .. } | OOp::PrivSet(_, o, _, v))) => (set, vec![*o, *v], true),
        ("arrlen", LOp::GetIC(_, o, _) | LOp::Opt(OOp::GetM(_, o, _))) => ("tsn2_num(((TsnArr2 *)tsn2_o($0))->len)".into(), vec![*o], true),
        ("strlen", LOp::GetIC(_, o, _) | LOp::Opt(OOp::GetM(_, o, _))) => ("tsn2_num(tsn2_s($0)->len)".into(), vec![*o], true),
        // the load of a method whose call is fixed
        ("none", LOp::Opt(OOp::LoadM(_, o, _, _) | OOp::GetM(_, o, _))) => ("((void)$0, TSN2_UNDEF)".into(), vec![*o], true),
        ("code", LOp::CallMethodIC(_, o, _, a) | LOp::Opt(OOp::CallM(_, o, _, a) | OOp::CallMF(_, o, _, a))) => (call(1, a.len()), std::iter::once(*o).chain(a.iter().copied()).collect(), false),
        ("code", LOp::Opt(OOp::CallMD(_, o, _, _, _, va, _) | OOp::CallMDF(_, o, _, _, _, va, _))) => (call(1, va.len()), std::iter::once(*o).chain(va.iter().copied()).collect(), false),
        _ => return None,
    })
}

/// `text` of a Raw operation with its operands' names
pub fn raw_text(text: &str, val: &dyn Fn(LVal) -> String, xs: &[LVal]) -> String {
    let mut o = String::new();
    let mut it = text.char_indices().peekable();
    while let Some((_, c)) = it.next() {
        if c != '$' {
            o.push(c);
            continue;
        }
        if !it.peek().is_some_and(|&(_, d)| d.is_ascii_digit()) {
            o.push(c);
            continue;
        }
        let mut n = 0usize;
        while let Some(&(_, d)) = it.peek() {
            let Some(v) = d.to_digit(10) else { break };
            n = n * 10 + v as usize;
            it.next();
        }
        o.push_str(&val(xs[n]));
    }
    o
}

/// The counter of instruction `j` of block `bi` (a C statement), or nothing.
pub fn count(f: &LFunc, strs: &Strings, bi: usize, j: usize, i: &LInst, v: &dyn Fn(LVal) -> String, site: &dyn Fn(u32) -> String, kname: &dyn Fn(&str) -> String) -> String {
    if !on() {
        return String::new();
    }
    let ks = |k: u32| strs.list[k as usize].clone();
    if origin_on() {
        if let Some(t) = copies(f, strs, i, v) {
            return t;
        }
    }
    let kn = |k: u32| kname(&strs.list[k as usize]);
    let ic = |n: u32, o: &LVal, k: u32, store: bool| format!("tsn2_acn_ic(&ac_, {}, {}, &ic{}, -1, {store}, false)", v(*o), kn(k), site(n));
    let known = |o: &LVal, k: u32, w: &str, store: bool| format!("tsn2_acn_ic(&ac_, {}, {}, NULL, {w}, {store}, false)", v(*o), kn(k));
    let pic = |n: u32, o: &LVal, k: u32, call: bool| format!("tsn2_acn_pic(&ac_, {}, {}, pic{}, {call})", v(*o), kn(k), site(n));
    let hit = || "tsn2_acn_hit(&ac_)".to_string();
    let dynv = |x: &LVal| format!("tsn2_acn_note(&ac_, {}, TSN2_AW_OWN, TSN2_AC_NONE, 0)", v(*x));
    let guard = |o: &LVal, list: &[(super::predict::Shape, u32)]| {
        let t: Vec<String> = list.iter().map(|(sh, _)| format!("tsn2_o({})->hc == v{}", v(*o), sh.cname())).collect();
        format!("tsn2_isobj({}) && ({}) ? TSN2_AC_GUARD : -1", v(*o), t.join(" || "))
    };
    let hci = |o: &LVal, d: super::hir::DeclId| format!("tsn2_isobj({0}) && tsn2_o({0})->hc == {1} ? TSN2_AC_GUARD : -1", v(*o), super::lir_opt::hci(d));
    let (op, key, c) = match &i.op {
        LOp::GetIC(n, o, k) => ("get", ks(*k), ic(*n, o, *k, false)),
        LOp::SetIC(n, o, k, _) => ("set", ks(*k), ic(*n, o, *k, true)),
        LOp::GetElemV(o, k) => ("elem", String::new(), format!("tsn2_acn_elem(&ac_, {}, {}, false, false)", v(*o), v(*k))),
        LOp::SetElemV(o, k, _) => ("elemset", String::new(), format!("tsn2_acn_elem(&ac_, {}, {}, true, false)", v(*o), v(*k))),
        LOp::CallMethodElem(o, k, _) => ("elemcall", String::new(), format!("tsn2_acn_elem(&ac_, {}, {}, false, true)", v(*o), v(*k))),
        LOp::CallMethodIC(n, o, k, _) => ("call", ks(*k), format!("tsn2_acn_ic(&ac_, {}, {}, &ic{}, -1, false, true)", v(*o), kn(*k), site(*n))),
        LOp::GlobalIC(n, k) => ("global", ks(*k), format!("tsn2_acn_ic(&ac_, tsn2_ov(tsn2_global), {}, &ic{}, -1, false, false)", kn(*k), site(*n))),
        LOp::LoadMod(_) => ("modvar", String::new(), hit()),
        LOp::StoreMod(..) => ("modset", String::new(), hit()),
        LOp::LoadCell(_) => ("cell", String::new(), hit()),
        LOp::CallDirect(..) => ("fncall", String::new(), hit()),
        LOp::Call(g, ..) => ("fncall", String::new(), format!("tsn2_acn_call(&ac_, {}, false)", v(*g))),
        LOp::Construct(g, ..) => ("new", String::new(), format!("tsn2_acn_call(&ac_, {}, false)", v(*g))),
        LOp::NewObj(..) => ("lit", String::new(), hit()),
        LOp::VRel(op, ..) => ("rel", format!("{op:?}"), hit()),
        // generic operations on values (the dynamic-point list, tools/ago-points.py): the operand's kind / class each time
        LOp::VAdd(a, _) => ("arith", "+".into(), dynv(a)),
        LOp::VCmp(op, a, _) => ("cmp", format!("{op:?}"), dynv(a)),
        LOp::VToStr(a) => ("tostr", String::new(), dynv(a)),
        LOp::ToNumV(a) | LOp::ToNumMixV(a) => ("tonum", String::new(), dynv(a)),
        LOp::TruthyV(a) => ("truthy", String::new(), dynv(a)),
        // the same operations on unboxed values: static (the denominator of the dynamic share)
        LOp::F64Bin(op, ..) => ("arith", format!("{op:?}"), hit()),
        LOp::F64Cmp(op, ..) => ("cmp", format!("{op:?}"), hit()),
        LOp::F64Neg(_) | LOp::F64BitNot(_) => ("arith", "unary".into(), hit()),
        LOp::BoolNot(_) | LOp::BoolEq(..) | LOp::TruthyF64(_) => ("truthy", "static".into(), hit()),
        LOp::Rt(n, xs) if !xs.is_empty() && (n.ends_with("_v") || matches!(*n, "tsn2_tonumeric" | "tsn2_looseeq" | "tsn2_lt" | "tsn2_le" | "tsn2_gt" | "tsn2_ge")) => ("arith", n.trim_start_matches("tsn2_").to_string(), dynv(&xs[0])),
        LOp::Rt(n, xs) => match *n {
            "tsn2_def_field" => ("deffield", String::new(), format!("if (tsn2_isstr({1}) && tsn2_s({1})->interned) tsn2_acn_ic(&ac_, {0}, tsn2_s({1}), NULL, -1, true, false); else tsn2_acn_hit(&ac_)", v(xs[0]), v(xs[1]))),
            "tsn2_priv_add_field" | "tsn2_priv_add_method" => ("privadd", String::new(), format!("tsn2_acn_priv(&ac_, {}, {}, NULL, true)", v(xs[0]), v(xs[1]))),
            "tsn2_get_super" | "tsn2_set_super" | "tsn2_priv_has" | "tsn2_priv_add_accessor" => ("rt", n.to_string(), hit()),
            _ => return String::new(),
        },
        LOp::Opt(o) => match o {
            OOp::LoadSlot(..) => ("get", String::new(), hit()),
            OOp::StoreSlot(..) => ("set", String::new(), hit()),
            OOp::LocalGet(_) => ("get", "(local)".into(), hit()),
            OOp::LocalSet(..) => ("set", "(local)".into(), hit()),
            OOp::GetGuard(n, o, k, l) => ("get", ks(*k), format!("{{ int g_ = {}; tsn2_acn_ic(&ac_, {}, {}, &ic{}, g_, false, false); }}", guard(o, l), v(*o), kn(*k), site(*n))),
            OOp::SetGuard(n, o, k, l, _) => ("set", ks(*k), format!("{{ int g_ = {}; tsn2_acn_ic(&ac_, {}, {}, &ic{}, g_, true, false); }}", guard(o, l), v(*o), kn(*k), site(*n))),
            OOp::InstGet { o, k, proven: true, .. } => ("get", ks(*k), known(o, *k, "TSN2_AC_STATIC", false)),
            OOp::InstSet { o, k, proven: true, .. } => ("set", ks(*k), known(o, *k, "TSN2_AC_STATIC", true)),
            OOp::InstDef { o, k, proven: true, .. } => ("deffield", ks(*k), known(o, *k, "TSN2_AC_STATIC", true)),
            OOp::InstGet { site: n, o, k, d, .. } => ("get", ks(*k), format!("tsn2_acn_ic(&ac_, {}, {}, &ic{}, {}, false, false)", v(*o), kn(*k), site(*n), hci(o, *d))),
            OOp::InstSet { site: n, o, k, d, .. } => ("set", ks(*k), format!("tsn2_acn_ic(&ac_, {}, {}, &ic{}, {}, true, false)", v(*o), kn(*k), site(*n), hci(o, *d))),
            OOp::InstDef { o, k, d, .. } => ("deffield", ks(*k), known(o, *k, &hci(o, *d), true)),
            OOp::GetM(n, o, k) => ("get", ks(*k), pic(*n, o, *k, true)),
            OOp::LoadM(n, o, k, super::lir_opt::LoadMK::Test(t)) => ("strmaybe", ks(*k), format!("({}({}) ? (void){} : (void){})", t, v(*o), hit(), pic(*n, o, *k, true))),
            OOp::LoadM(n, o, k, _) => ("loadm", ks(*k), pic(*n, o, *k, true)),
            OOp::CallM(n, o, k, _) => ("call", ks(*k), pic(*n, o, *k, true)),
            // (a ProtoDirect call whose method is the predicted function calls its direct entry: no callee look counted)
            OOp::CallMD(n, o, k, d, ..) => ("calld", ks(*k), format!("tsn2_acn_picd(&ac_, {}, {}, pic{}, (TsnCode2)e_{:016x})", v(*o), kn(*k), site(*n), d.0)),
            // (the load counted the lookup)
            OOp::CallMF(m, _, k, _) => ("callf", ks(*k), format!("tsn2_acn_call(&ac_, {}, true)", v(*m))),
            OOp::CallMDF(m, _, k, d, ..) => ("calldf", ks(*k), format!("tsn2_acn_calld(&ac_, {}, (TsnCode2)e_{:016x})", v(*m), d.0)),
            OOp::PrivGet(n, o, k) => ("privget", String::new(), format!("tsn2_acn_priv(&ac_, {}, {}, pic{}, false)", v(*o), v(*k), site(*n))),
            OOp::PrivSet(n, o, k, _) => ("privset", String::new(), format!("tsn2_acn_priv(&ac_, {}, {}, pic{}, true)", v(*o), v(*k), site(*n))),
            OOp::MethodChk(_, k, _) | OOp::MethodChkN(_, k, _) => ("callp", ks(*k), hit()),
            OOp::Call { .. } | OOp::CallMaybe { .. } | OOp::CallG { .. } => ("fncall", String::new(), hit()),
            OOp::CallNative(n, ..) => ("native", n.to_string(), hit()),
            // (a string receiver takes the native: a hit; anything else the IC call)
            OOp::CallNativeS(n, f, o, k, _) => ("strmaybe", ks(*k), format!("({}({}) ? (void){} : (void){})", super::lir_opt::native_test(f), v(*o), hit(), pic(*n, o, *k, true))),
            OOp::StartsWithCat(Some((n, k)), o, _) => ("strmaybe", ks(*k), format!("(tsn2_isstr({}) ? (void){} : (void){})", v(*o), hit(), pic(*n, o, *k, true))),
            OOp::StartsWithCatM(_, _, k, _) => ("native", ks(*k), hit()),
            OOp::StartsWithCat(None, ..) => ("native", "tsn2p_startswith".into(), hit()),
            OOp::StrFn(n, ..) => ("native", n.to_string(), hit()),
            OOp::StrCharCode(..) => ("native", "charCodeAt".into(), hit()),
            OOp::ArrPush(..) | OOp::ArrPushF(..) => ("native", "push".into(), hit()),
            OOp::MathFn(n, _) => ("native", n.to_string(), hit()),
            OOp::ArrLen(_) | OOp::TaLen(_) | OOp::StrLen(_) => ("get", "length".into(), hit()),
            OOp::NewInst { .. } => ("new", String::new(), hit()),
            OOp::NewLit(..) | OOp::LitTree(_) => ("lit", String::new(), hit()),
            OOp::ArrGet(..) | OOp::ArrGetD(..) | OOp::ArrGetDN(..) | OOp::ArrGetIN(..) | OOp::ArrGetV(..) | OOp::ArrGetF(..) | OOp::ArrGetFN(..) | OOp::TaGet(..) | OOp::DvGet { .. } => ("elem", "(array)".into(), hit()),
            OOp::ArrSet(..) | OOp::ArrSetD(..) | OOp::ArrSetV(..) | OOp::ArrSetF(..) | OOp::TaSet(..) => ("elemset", "(array)".into(), hit()),
            _ => return String::new(),
        },
        _ => return String::new(),
    };
    let wh = place(f, i);
    const ACC_SEC: &str = if cfg!(target_os = "macos") { "__DATA,tsn2_acc" } else { "tsn2_acc" };
    format!(
        "  {{ static TsnAccN2 ac_ __attribute__((section(\"{ACC_SEC}\"), used, aligned(8))) = {{ 0x{:016x}ull, {bi}, {j}, \"{op}\", {}, {} }}; {c}; }}\n",
        f.id.0,
        cstr(&key),
        cstr(&wh)
    )
}

/// The origin census: the objects a key-copying operation reads and writes (`{...a}`, rest, `Object.assign(t, s)`): one
/// pseudo access site per operand (op `copy-tgt` / `copy-src`), so that the dump says their hidden classes and origins.
fn copies(f: &LFunc, strs: &Strings, i: &LInst, v: &dyn Fn(LVal) -> String) -> Option<String> {
    let ks = |k: u32| strs.list[k as usize].as_str();
    let (what, t, src): (&str, LVal, Vec<LVal>) = match &i.op {
        LOp::Rt("tsn2_copy_data_props", xs) if xs.len() >= 2 => ("spread", xs[0], vec![xs[1]]),
        LOp::CallMethodIC(_, _, k, a) | LOp::Opt(OOp::CallM(_, _, k, a) | OOp::CallMF(_, _, k, a)) if ks(*k) == "assign" && !a.is_empty() => ("assign", a[0], a[1..].to_vec()),
        LOp::Opt(OOp::CallMD(_, _, k, _, _, va, _) | OOp::CallMDF(_, _, k, _, _, va, _)) if ks(*k) == "assign" && !va.is_empty() => ("assign", va[0], va[1..].to_vec()),
        LOp::Opt(OOp::CallNative(n, _, a)) if n.contains("assign") && !a.is_empty() => ("assign", a[0], a[1..].to_vec()),
        _ => return None,
    };
    let wh = cstr(&place(f, i));
    const ACC_SEC: &str = if cfg!(target_os = "macos") { "__DATA,tsn2_acc" } else { "tsn2_acc" };
    let one = |op: &str, x: LVal| format!("  {{ static TsnAccN2 ac_ __attribute__((section(\"{ACC_SEC}\"), used, aligned(8))) = {{ 0x{:016x}ull, 0, 0, \"{op}\", \"{what}\", {wh} }}; tsn2_acn_note(&ac_, {}, TSN2_AW_OWN, TSN2_AC_NONE, 0); }}\n", f.id.0, v(x));
    let mut o = one("copy-tgt", t);
    for x in src {
        o.push_str(&one("copy-src", x));
    }
    Some(o)
}

/// `file:line:col:function` of an instruction (the whole path in the origin census)
pub(crate) fn place(f: &LFunc, i: &LInst) -> String {
    let at = f.locs.iter().find(|l| l.off == i.src);
    let file = at.or(f.locs.first()).map_or("?", |l| if origin_on() { l.url.as_str() } else { l.url.rsplit('/').next().unwrap_or("?") });
    let lib = at.or(f.locs.first()).is_some_and(|l| l.url.starts_with("tsn:/lib/"));
    // (`@<offset>`: the instruction's source offset, the line of an operation that names no location: tools/ago-profile.py)
    format!("{}{}:{}:{}:{}@{}", if lib { "lib!" } else { "" }, file, at.map_or(0, |l| l.line), at.map_or(0, |l| l.col), f.name, if i.src == u32::MAX { -1 } else { i.src as i64 })
}

/// The origin census: after instruction `i` (its value made), the statement that marks the object it made or returned.
pub fn tag(f: &LFunc, strs: &Strings, i: &LInst, v: &dyn Fn(LVal) -> String) -> String {
    if !origin_on() || f.tys.get(i.dst as usize) != Some(&super::lir::LTy::V) {
        return String::new();
    }
    let ks = |k: u32| strs.list[k as usize].clone();
    // keep: 1 = only an object without an origin yet (a call's result)
    let (op, keep) = match &i.op {
        LOp::NewObj(..) | LOp::Opt(OOp::NewLit(..) | OOp::LitTree(_)) => ("lit".to_string(), 0),
        LOp::Opt(OOp::NewInst { .. }) | LOp::Construct(..) => ("new".to_string(), 0),
        LOp::Rt("tsn2_copy_data_props" | "tsn2_spread_obj" | "tsn2_spread_obj0", _) => ("spread".to_string(), 0),
        LOp::CallMethodIC(_, _, k, _) | LOp::Opt(OOp::CallM(_, _, k, _) | OOp::CallMD(_, _, k, ..) | OOp::CallMF(_, _, k, _) | OOp::CallMDF(_, _, k, ..)) => {
            let k = ks(*k);
            let keep = if k == "assign" { 0 } else { 1 };
            (format!("call:{k}"), keep)
        }
        LOp::Opt(OOp::CallNative(n, ..)) => (format!("call:{n}"), if n.contains("assign") { 0 } else { 1 }),
        LOp::Native(n, _) => (format!("call:{n}"), 1),
        LOp::Call(..) | LOp::CallMethodElem(..) | LOp::CallDirect(..) | LOp::Opt(OOp::Call { .. } | OOp::CallMaybe { .. } | OOp::CallG { .. }) => ("call".to_string(), 1),
        _ => return String::new(),
    };
    const ORG_SEC: &str = if cfg!(target_os = "macos") { "__DATA,tsn2_org" } else { "tsn2_org" };
    format!("  {{ static TsnOrg2 og_ __attribute__((section(\"{ORG_SEC}\"), used, aligned(8))) = {{ {}, {} }}; tsn2_org_tag({}, &og_, {keep}); }}\n", cstr(&op), cstr(&place(f, i)), v(i.dst))
}

fn cstr(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' && c != '?' { c } else { '_' }).collect();
    format!("\"{t}\"")
}

/// The dynamic-point list's parameter points (tools/ago-points.py): at the direct entry, the kind / class of each tagged
/// parameter (`param <i>`) and of `this` in methods. Only in census builds.
pub fn entry(f: &LFunc) -> String {
    if !on() || f.is_init {
        return String::new();
    }
    let wh = cstr(&format!("{}:{}", place_head(f), f.name));
    let mut o = String::new();
    let mut one = |key: String, x: &str| {
        const ACC_SEC: &str = if cfg!(target_os = "macos") { "__DATA,tsn2_acc" } else { "tsn2_acc" };
        let _ = std::fmt::Write::write_fmt(&mut o, format_args!("  {{ static TsnAccN2 ac_ __attribute__((section(\"{ACC_SEC}\"), used, aligned(8))) = {{ 0x{:016x}ull, 0, 0, \"param\", {}, {wh} }}; tsn2_acn_note(&ac_, {x}, TSN2_AW_OWN, TSN2_AC_NONE, 0); }}\n", f.id.0, cstr(&key)));
    };
    if matches!(f.kind, super::hir::FnKind::Method) {
        one("this".into(), "this_");
    }
    for (i, t) in f.ptys.iter().enumerate() {
        if *t == super::lir::LTy::V && !(f.rest && i + 1 == f.ptys.len()) {
            one(format!("{i}"), &format!("a{i}"));
        }
    }
    o
}

/// `file:line:col` of a function's first location
fn place_head(f: &LFunc) -> String {
    let at = f.locs.first();
    format!("{}:{}:{}", at.map_or("?", |l| l.url.rsplit('/').next().unwrap_or("?")), at.map_or(0, |l| l.line), at.map_or(0, |l| l.col))
}
