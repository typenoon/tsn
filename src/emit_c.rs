//! LIR → C (release backend). One C function per LIR function, blocks are labels, SSA values are locals; block-parameter
//! passing is a parallel copy through temporaries. Names are content-addressed (DeclId), so emission order never changes text.
use super::hir::{BinOp, DeclId};
use super::emit_gc;
use super::hir::FnKind;
use super::lir::{LBlock, LExc, LFunc, LInst, LOp, LTerm, LTy, LVal, Strings};
use super::predict::Shape;
use std::fmt::Write;

#[path = "emit_c_exc.rs"]
mod exc;
#[path = "emit_c_site.rs"]
mod sited;
pub(crate) use exc::{live_in, operands, reads, succs};
#[path = "emit_c_cold.rs"]
mod cold;
#[path = "emit_c_dispatch.rs"]
pub(crate) mod dispatch;
#[path = "emit_c_split.rs"]
pub mod split;
#[path = "emit_c_layout.rs"]
pub mod layout;
#[path = "emit_c_rtnames.rs"]
mod rtnames;
#[path = "emit_c_fnsrc.rs"]
pub mod fnsrc;
#[path = "emit_c_consts.rs"]
pub mod consts;
#[path = "emit_c_static.rs"]
pub mod statics;
#[path = "emit_c_fast.rs"]
pub mod fast;
#[path = "emit_c_fields.rs"]
mod fields;
pub(crate) use fields::group_fields_on;
#[path = "emit_c_switch.rs"]
mod switch;
#[path = "emit_c_srcpos.rs"]
pub mod srcpos;
#[path = "emit_c_entry.rs"]
mod entry_shared;
#[cfg(feature = "forge")]
#[path = "emit_forge.rs"]
pub mod forge;

/// A function's name as the text of a `//` comment: a name can be any property key (php-parser's lexer has a method
/// named `\`, which made the comment run on into the next line and swallow a declaration), so line breaks and other
/// control characters are spaces and a backslash is written as a slash.
fn cmt(name: &str) -> String {
    name.chars().map(|c| if c == '\\' { '/' } else if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c }).collect()
}
fn fname(d: DeclId) -> String {
    format!("f_{:016x}", d.0)
}
/// the generic entry ([[Call]] convention) of a function
pub(crate) fn ename(d: DeclId) -> String {
    format!("e_{:016x}", d.0)
}
/// the [[Construct]] entry of a constructor function
fn cname(d: DeclId) -> String {
    format!("c_{:016x}", d.0)
}
fn gname(d: DeclId) -> String {
    format!("g_{:016x}", d.0)
}
/// a read keyed by a module-level symbol: entry 0 of its cache inline in one-file programs (TSN_V2_SYMPIC=0 off)
fn get_elem_s() -> &'static str {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *C.get_or_init(|| {
        std::env::var_os("TSN_V2_SPLIT").is_none_or(|d| d.is_empty()) && std::env::var("TSN_V2_SYMPIC").map_or(true, |v| v != "0")
    });
    if on { "tsn2p_get_elem_si" } else { "tsn2p_get_elem_s" }
}
/// the site cache of the element reads keyed by module-variable value k (LOp::GetElemV)
fn modkey_pic(f: &LFunc, k: LVal) -> String {
    format!("pek{:016x}_{k}", f.id.0)
}
fn cty(t: LTy) -> &'static str {
    match t {
        LTy::F64 => "double",
        LTy::Bool => "bool",
        LTy::V => "TsnV",
        LTy::Cell => "TsnV *",
        LTy::I32 | LTy::I64 => super::lir_opt::cty(t),
    }
}

/// Prefix of a BigInt constant in a unit's string list (a character no source string constant starts with here:
/// the name stays content-addressed and the unit format unchanged)
pub const BIGINT_MARK: &str = "\u{1}bigint:";

/// String constant names are content hashes, so text does not depend on the order constants were met.
pub(super) fn sname(s: &str) -> String {
    let mut h = crate::driver::Fnv::new();
    h.field(s.as_bytes());
    format!("s_{}", &h.hex()[..16])
}
/// the interned property-name pointer of a string constant
fn kname(s: &str) -> String {
    format!("k{}", &sname(s)[1..])
}
fn site(f: &LFunc, n: u32) -> String {
    format!("{}_{n}", &fname(f.id)[2..])
}

/// a function's `name` as a C string constant, defined once by `link` (so a function's C does not depend on others)
pub(crate) fn nmname(d: DeclId) -> String {
    format!("nm_{:016x}", d.0)
}
/// the arguments after the [[Call]] entry when making a function object: its [[Construct]] entry (or NULL) and the
/// instance inline-capacity hint, both defined by `link` (`ct_`/`cap_`) so a unit does not depend on other functions
fn f_ctor(d: DeclId) -> String {
    format!("ct_{0:016x}, TSN2_FNWORD(cap_{0:016x}, ln_{0:016x})", d.0)
}

/// One function's entry in the program's symbol table (`tsn2_fns`, Error.stack).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FnSym {
    pub id: u64,
    pub name: String,
    pub url: String,
    pub kind: u32,
}

/// One function's C, a pure function of its LIR: the unit of parallel emission and of the emission cache.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub id: DeclId,
    pub name: String,
    pub nparams: u32,
    /// has a [[Construct]] entry (ordinary functions, class constructors)
    pub construct: bool,
    /// its [[Construct]] entry is the runtime's (`plain_ctor`)
    pub plain_ctor: bool,
    /// instance inline-capacity hint (constructors)
    pub inst_hint: u32,
    /// the function object's `length` (ln_ constant)
    pub length: u32,
    /// direct-entry signature (parameter and result representations)
    pub ptys: Vec<LTy>,
    pub rty: LTy,
    /// hidden classes the text names (hcl_ constants, defined by `link`)
    pub shapes: Vec<Shape>,
    /// module variables kept unboxed (their C type; the rest are TsnV)
    pub mods: Vec<(DeclId, LTy)>,
    /// the strings the text names (s_/k_ constants, defined by `link`)
    pub strings: Vec<String>,
    /// the source-line texts its error locations name (lt_ constants, defined by `link`; emit_c_exc.rs)
    pub lines: Vec<srcpos::SrcLine>,
    /// the function's IC statics, body, and position table
    pub text: String,
    /// the function's [[Call]] / [[Construct]] entries (`e_` / `c_`, omitted when never referenced)
    pub entry_text: String,
    /// what the text assumes about other units (direct-call signatures, module variables): checked by lir_verify::link_check
    pub assumed: super::lir_verify::Assumed,
    /// dynamic module-evaluation sequences named by this unit (tsn2_eval_mods(tsn2_mseq_<h>, <n>))
    pub mod_seqs: Vec<(u64, Vec<super::hir::ModStep>)>,
    /// function symbol entries (this function + any MIR-inlined functions) for global `tsn2_fns` / `tsn2_fnstr`
    pub fnsyms: Vec<FnSym>,
}

/// An ordinary function that uses neither `this` nor new.target: `new f()` goes through its [[Call]] entry, so one
/// [[Construct]] entry serves all of them (rt/tsn2_class.h tsn2_plain_ctor). (Nothing speaks for it being a constructor.)
fn plain_ctor(f: &LFunc) -> bool {
    f.kind == FnKind::Normal && f.hint.is_none() && f.rcon.is_none() && !f.blocks.iter().flat_map(|b| &b.insts).any(|i| matches!(i.op, LOp::This | LOp::NewTarget))
}

impl Unit {
    /// the C name of its [[Construct]] entry
    fn ctor(&self) -> String {
        if !self.construct {
            "NULL".into()
        } else if self.plain_ctor {
            "tsn2_plain_ctor".into()
        } else {
            cname(self.id)
        }
    }
    /// the C prototype of its own [[Construct]] entry
    fn ctor_proto(&self) -> Option<String> {
        (self.construct && !self.plain_ctor).then(|| format!("TsnV {}(TsnFn2 *self, int argc, const TsnV *argv, TsnV nt_);", cname(self.id)))
    }
}

pub(super) fn mseq_hash(steps: &[super::hir::ModStep]) -> u64 {
    let mut h = crate::driver::Fnv::new();
    for s in steps {
        h.field(&s.flag.0.to_le_bytes());
        h.field(&s.func.0.to_le_bytes());
        h.field(&[s.kind as u8]);
    }
    u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0)
}

pub(super) fn emit_mod_tables(o: &mut String, units: &[&Unit], split: bool, declared_fns: &rustc_hash::FxHashSet<DeclId>) {
    use super::hir::{ModEvalKind, ModStep};
    use rustc_hash::{FxHashMap, FxHashSet};
    let mut seqs: std::collections::BTreeMap<u64, &[ModStep]> = std::collections::BTreeMap::new();
    for u in units {
        for (h, steps) in &u.mod_seqs {
            seqs.entry(*h).or_insert(steps.as_slice());
        }
    }
    if seqs.is_empty() {
        return;
    }
    let mut tab: Vec<ModStep> = Vec::new();
    let mut idx_of: FxHashMap<ModStep, usize> = FxHashMap::default();
    for steps in seqs.values() {
        for &s in *steps {
            if !idx_of.contains_key(&s) {
                idx_of.insert(s, tab.len());
                tab.push(s);
            }
        }
    }
    if split {
        let mut flags: FxHashSet<DeclId> = FxHashSet::default();
        let mut fns: FxHashSet<DeclId> = FxHashSet::default();
        for &s in &tab {
            if s.kind != ModEvalKind::Guarded && flags.insert(s.flag) {
                let _ = writeln!(o, "extern TsnV {};", gname(s.flag));
            }
            if !declared_fns.contains(&s.func) && fns.insert(s.func) {
                let _ = writeln!(o, "TsnV {}(TsnV *env, TsnV this_, TsnV nt_);", fname(s.func));
            }
        }
    }
    o.push_str("const TsnModStep2 tsn2_mod_tab[] = {\n");
    for &s in &tab {
        let fl = if s.kind == ModEvalKind::Guarded { "NULL".to_string() } else { format!("&{}", gname(s.flag)) };
        let _ = writeln!(o, "  {{ {fl}, {}, {} }},", fname(s.func), s.kind as u8);
    }
    o.push_str("};\n");
    let storage = if split { "const" } else { "static const" };
    for (h, steps) in seqs {
        let mut bytes: Vec<u8> = Vec::with_capacity(steps.len() * 2);
        let mut prev = 0i64;
        for &s in steps {
            let cur = idx_of[&s] as i64;
            let d = cur - prev;
            prev = cur;
            let mut u = ((d << 1) ^ (d >> 63)) as u64;
            loop {
                let b = (u & 0x7f) as u8;
                u >>= 7;
                if u == 0 {
                    bytes.push(b);
                    break;
                }
                bytes.push(b | 0x80);
            }
        }
        let _ = writeln!(o, "{storage} uint8_t tsn2_mseq_{h:016x}[] = {};", srcpos::c_bin(&bytes));
    }
}

/// Scans C text `t` for references to [[Call]]/[[Construct]] entries (`e_`/`c_`/`nm_`/`ct_`/`fo_`) and function-object
/// caches (`fo_`), recording their 64-bit function IDs so unused entries and GC roots are pruned (REPORT-v2size §11 Option 3).
pub(super) fn scan_entry_refs(t: &str, used_e: &mut rustc_hash::FxHashSet<u64>, used_fo: &mut rustc_hash::FxHashSet<u64>) {
    let b = t.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while let Some(off) = t[i..].find('_') {
        let u = i + off;
        i = u + 1;
        if u + 17 > b.len() || !b[u + 1..u + 17].iter().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) || (u + 17 < b.len() && ident(b[u + 17])) {
            continue;
        }
        let mut s = u;
        while s > 0 && b[s - 1].is_ascii_lowercase() {
            s -= 1;
        }
        if s > 0 && ident(b[s - 1]) {
            continue;
        }
        match &t[s..u] {
            "fo" => {
                if let Ok(v) = u64::from_str_radix(&t[u + 1..u + 17], 16) {
                    used_fo.insert(v);
                    used_e.insert(v);
                }
                i = u + 17;
            }
            "e" | "c" | "nm" | "ct" => {
                if let Ok(v) = u64::from_str_radix(&t[u + 1..u + 17], 16) {
                    used_e.insert(v);
                }
                i = u + 17;
            }
            _ => {}
        }
    }
}

pub fn emit_unit(f: &LFunc, strs: &Strings) -> Unit {
    let mut text = String::new();
    func(&mut text, f, strs);
    let mut entry_text = String::new();
    entry(&mut entry_text, f);
    let mut mod_seqs: Vec<(u64, Vec<super::hir::ModStep>)> = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .filter_map(|i| match &i.op {
            LOp::EvalMods(steps) => Some((mseq_hash(steps), steps.clone())),
            _ => None,
        })
        .collect();
    mod_seqs.sort_by_key(|(h, _)| *h);
    mod_seqs.dedup_by_key(|(h, _)| *h);
    Unit {
        id: f.id,
        name: f.name.clone(),
        nparams: f.nparams,
        construct: f.kind.constructs(),
        plain_ctor: plain_ctor(f),
        inst_hint: f.inst_hint,
        length: f.length,
        ptys: f.ptys.clone(),
        rty: f.rty,
        shapes: f.shapes.clone(),
        mods: f.mods.clone(),
        strings: strs.list.clone(),
        lines: srcpos::lines(f),
        text,
        entry_text,
        assumed: Default::default(),
        mod_seqs,
        fnsyms: exc::fnsyms(f),
    }
}

/// Emit the globally deduplicated, id-sorted `tsn2_fns_tab` (section `tsn2_fns`, zero pointers) with all name/url strings
/// interned into `pool` (packed section `tsn2_fnstr`).
pub(super) fn emit_fnsyms(o: &mut String, units: &[&Unit], pool: &mut srcpos::StrPool) {
    let mut syms: Vec<&FnSym> = units.iter().flat_map(|u| u.fnsyms.iter()).collect();
    syms.sort_by(|a, b| (a.id, a.kind, a.name.as_str(), a.url.as_str()).cmp(&(b.id, b.kind, b.name.as_str(), b.url.as_str())));
    syms.dedup_by_key(|s| s.id);
    let _ = writeln!(o, "const TsnFnSym2 tsn2_fns_tab[] __attribute__((TSN2_DATA_SECTION(tsn2_fns), used, aligned(8))) = {{");
    for s in &syms {
        let no = pool.intern(&s.name);
        let uo = pool.intern(&s.url);
        let _ = writeln!(o, "  {{ 0x{:016x}ULL, {no}, {uo}, {} }},", s.id, s.kind);
    }
    let _ = writeln!(o, "  {{ 0, 0, 0, 0 }}\n}};\nconst uint32_t tsn2_fns_n = {};", syms.len());
}

/// A failed AGO guard calls this (emit_c.rs hint_entry): the path after it is predicted never taken.
pub(super) const AGO_MISS: &str = "static __attribute__((cold, noinline, unused)) void tsn2_ago_miss(void) { __asm__ volatile(\"\"); }\n";

/// The whole program from its function units. `inits`: the module init functions in evaluation order (ESM:
/// dependencies first). Everything is sorted by content-addressed name, so the text does not depend on unit order.
/// `esm`: the entry is an ES module (its top level's microtasks run before process.nextTick callbacks).
/// the program may reach the global object by a computed name or enumerate it (src/compile.rs `dyn_global`): every
/// built-in group is installed then
pub static DYN_GLOBAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The built-in groups the program installs (rt/tsn2_lib.h tsn2_grp_*): main's lines setting their installers. A group is
/// installed when the program's C (its strings, the pinned globals) names one of its names, or has a RegExp literal, or
/// may reach the global object dynamically (DYN_GLOBAL); a group left out is left out of the link too. TSN_V2_GROUPS=all,
/// or no text (the split main): every one.
pub fn group_inits(text: &[&str]) -> String {
    const GROUPS: &[(&str, &str, &[&str])] = &[
        // (match / matchAll / search make a RegExp of a string argument; an object separator of split, a [Symbol.split]
        // one too, goes through RegExp's code: "Symbol" with "split", below)
        ("regexp", "tsn2_regexp_grp", &["\"RegExp\"", "\"match\"", "\"matchAll\"", "\"search\"", "tsn2_regexp_lit", "TsnRegLit2"]),
        ("date", "tsn2_date_init", &["\"Date\""]),
        ("json", "tsn2_json_init", &["\"JSON\""]),
        ("normalize", "tsn2_normalize_init", &["\"normalize\""]),
        ("math", "tsn2_math_grp", &["\"Math\""]),
        ("coll", "tsn2_coll_grp", &["\"Map\"", "\"Set\""]),
        ("case", "tsn2_case_grp", &["\"toUpperCase\"", "\"toLowerCase\"", "\"toLocaleUpperCase\"", "\"toLocaleLowerCase\""]),
        // (no proxy exists without the constructor: the runtime reaches the proxy internal methods through tsn2_pxh)
        ("proxy", "tsn2_proxy_grp", &["\"Proxy\""]),
        ("reflect", "tsn2_reflect_grp", &["\"Reflect\""]),
    ];
    let all = text.is_empty() || DYN_GLOBAL.load(std::sync::atomic::Ordering::Relaxed) || std::env::var("TSN_V2_GROUPS").is_ok_and(|v| v == "all");
    let mut o = String::new();
    for (g, init, names) in GROUPS {
        let has = |n: &str| text.iter().any(|t| t.contains(n));
        if all || names.iter().any(|n| has(n)) || (*g == "regexp" && has("\"Symbol\"") && has("\"split\"")) {
            let _ = writeln!(o, "  tsn2_grp_{g} = {init};");
        }
    }
    method_inits(&mut o, text, all);
    o
}

/// the program's names (src/strip_scan.rs; None: not scanned, every method is installed)
pub static METHOD_NAMES: std::sync::Mutex<Option<rustc_hash::FxHashSet<String>>> = std::sync::Mutex::new(None);
/// the program may read a built-in method by a name only known at run time (src/strip_scan.rs): every one is installed
pub static DYN_MEMBER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Per-method stripping (rt/tsn2_obj.h, rt/tsn2_mtab.h): main's lines setting the natives of the built-in methods the
/// program may use — one whose name the program has (its sources' words, its C's strings) or that the runtime itself looks
/// up (TSN2_MK). Every one when the program may reach them dynamically (DYN_MEMBER, DYN_GLOBAL), lists a built-in
/// object's own names (Object.getOwnPropertyNames / getOwnPropertyDescriptors, Reflect), or `all`.
fn method_inits(o: &mut String, text: &[&str], all: bool) {
    const MTAB: &str = include_str!("../rt/tsn2_mtab.h");
    let names = METHOD_NAMES.lock().unwrap();
    let all = all
        || DYN_MEMBER.load(std::sync::atomic::Ordering::Relaxed)
        || std::env::var("TSN_V2_METHODS").is_ok_and(|v| v == "all")
        || names.as_ref().is_none_or(|n| ["getOwnPropertyNames", "getOwnPropertyDescriptors", "Reflect"].iter().any(|k| n.contains(*k)));
    let lit = |l: &str| l.split('"').nth(1).unwrap_or("").to_string();
    let keep: rustc_hash::FxHashSet<String> = MTAB.lines().filter(|l| l.starts_with("TSN2_MK(")).map(lit).collect();
    let mut done = rustc_hash::FxHashSet::default();
    for l in MTAB.lines().filter(|l| l.starts_with("TSN2_MT(")) {
        let f = &l[8..l.find(',').unwrap_or(8)];
        let n = lit(l);
        if done.contains(f) {
            continue;
        }
        let want = all || keep.contains(&n) || names.as_ref().is_some_and(|s| s.contains(&n)) || text.iter().any(|t| t.contains(&format!("\"{n}\"")));
        if want {
            done.insert(f.to_string());
            let _ = writeln!(o, "  tsn2_mp_{f} = {f};");
        }
    }
}

pub fn link(units: &[Unit], module_vars: &[DeclId], inits: &[DeclId], esm: bool, src: &fnsrc::Table, img: &super::modeval::Image, inline_predicates: &rustc_hash::FxHashSet<DeclId>, api: Option<&crate::embed_sig::Api>) -> String {
    let mut o = String::new();
    o.push_str("// generated by tsn v2 (docs/design-v2-ir.md)\n");
    // TSN2_HTTP / TSN2_ZLIB / TSN2_NET / TSN2_ICU…: the program's link set (lir_opt.rs link_set, added by prelude)
    o.push_str("#include \"tsn2.h\"\n#include \"tsn2_node.h\"\n#define TSN2_UFN static\n#define TSN2_ONCE\n");
    if let Some(api) = api {
        api.bindings(&mut o);
    }
    o.push_str(AGO_MISS);
    o.push_str(fast::PRAGMA);
    let mut consts: Vec<(String, &String)> = units.iter().flat_map(|u| u.strings.iter().chain(u.shapes.iter().flat_map(|s| s.keys.iter()))).map(|s| (sname(s), s)).collect();
    // the patterns the module inits are predicted to build (src/re_eval.rs): their matchers, within the cap
    let have: rustc_hash::FxHashSet<&str> = consts.iter().map(|c| c.1.as_str()).collect();
    let extra = super::re_pred::extra_marks(units.iter().map(|u| u.text.len()).sum(), &|m| have.contains(m));
    drop(have);
    consts.extend(extra.iter().flat_map(|(p, m)| [(sname(p), p), (sname(m), m)]));
    consts.sort();
    consts.dedup_by(|a, b| a.0 == b.0);
    let consts: Vec<(String, &str)> = consts.iter().map(|(n, s)| (n.clone(), s.as_str())).collect();
    consts::defs(&mut o, &consts, false);
    consts::intern_table(&mut o, &consts, false);
    super::regex_c::table(&mut o, &consts, false);
    let mut shapes: Vec<&Shape> = units.iter().flat_map(|u| u.shapes.iter()).collect();
    shapes.sort_by_key(|s| s.cname());
    shapes.dedup_by_key(|s| s.cname());
    consts::shapes(&mut o, &shapes, "static ");
    let si = statics::with_startup(img);
    o.extend(si.iter().map(|i| statics::obj_decls(img, *i)));
    let mut mv: Vec<_> = module_vars.to_vec();
    mv.sort();
    let typed: std::collections::BTreeMap<DeclId, LTy> = units.iter().flat_map(|u| u.mods.iter().copied()).collect();
    for d in &mv {
        let t = typed.get(d).copied().unwrap_or(LTy::V);
        let tagged = !typed.contains_key(d);
        let mut tail = statics::init_tail(img, *d, t);
        if tail.is_empty() && tagged {
            tail = " = TSN2_UNDEF".to_string();
        }
        let _ = writeln!(o, "static {} {}{tail};", cty(t), gname(*d));
        if tagged {
            consts::root(&mut o, &gname(*d));
        }
    }
    let mut sorted: Vec<&Unit> = units.iter().collect();
    sorted.sort_by_key(|u| u.id);
    let si_texts: Vec<String> = si.iter().map(|i| statics::module_fn(img, *i)).collect();
    let (mut used_e, mut used_fo) = (rustc_hash::FxHashSet::default(), rustc_hash::FxHashSet::default());
    for u in &sorted {
        scan_entry_refs(&u.text, &mut used_e, &mut used_fo);
    }
    for s in &si_texts {
        scan_entry_refs(s, &mut used_e, &mut used_fo);
    }
    for u in &sorted {
        let ps = ["TsnV *env".to_string(), "TsnV this_".to_string(), "TsnV nt_".to_string()].into_iter().chain(u.ptys.iter().enumerate().map(|(i, t)| format!("{} a{i}", cty(*t)))).collect::<Vec<_>>().join(", ");
        // module inits run once: gcc would then optimize them (and main) for size, e.g. `i % 3` as idiv in a hot top-level loop
        // noinline: with no init code left in main (string constants are static data), gcc would inline the module body
        // (static, called once) into main, and the backtrace of an error thrown there would have no JS frame
        // (AGO: hinted heat, src/heat.rs: gcc's hot / cold, cold ones in .text.unlikely and optimized for size)
        let hot = if inits.contains(&u.id) {
            "__attribute__((hot, noinline, TSN2_INIT_ATTR(section(\".text.tsn2_init\")))) "
        } else if inline_predicates.contains(&u.id) && u.assumed.calls.is_empty() && super::heat::c_attr(u.id).is_empty() {
            "inline __attribute__((always_inline)) "
        } else {
            super::heat::c_attr(u.id)
        };
        let _ = writeln!(o, "TSN2_UFN {hot}{} {}({ps}); // {}", cty(u.rty), fname(u.id), cmt(&u.name));
        if used_e.contains(&u.id.0) {
            let ecold = if !inits.contains(&u.id) && super::heat::c_attr(u.id).contains("cold") { "__attribute__((cold)) " } else { "" };
            let _ = writeln!(o, "TSN2_UFN {ecold}TsnV {}(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv);", ename(u.id));
            let _ = writeln!(o, "static const char {}[] = {}; enum {{ ln_{:016x} = {} }};", nmname(u.id), c_js_str(&u.name), u.id.0, u.length);
            if let Some(p) = u.ctor_proto() {
                let _ = writeln!(o, "TSN2_UFN {p}");
            }
            let _ = writeln!(o, "static const TsnCtor2 ct_{:016x} = {}; enum {{ cap_{:016x} = {} }};", u.id.0, u.ctor(), u.id.0, if u.construct { u.inst_hint } else { 0 });
        }
        if used_fo.contains(&u.id.0) {
            let _ = writeln!(o, "static TsnFn2 *fo_{:016x};", u.id.0);
            consts::oroot(&mut o, &format!("fo_{:016x}", u.id.0));
        }
    }
    o.push('\n');
    emit_mod_tables(&mut o, &sorted, false, &Default::default());
    for u in &sorted {
        o.push_str(&u.text);
        if used_e.contains(&u.id.0) {
            o.push_str(&u.entry_text);
        }
    }
    let plan = src.plan(&sorted);
    plan.emit_chunks(&mut o, "static ");
    src.emit_entries(&mut o, &sorted, &plan, false, &used_e);
    let mut fnstr = srcpos::StrPool::new();
    emit_fnsyms(&mut o, &sorted, &mut fnstr);
    src.index(&mut o, &sorted, &plan, &mut fnstr, false);
    fnstr.emit(&mut o);
    for s in si_texts {
        o.push_str(&s);
    }
    if let Some(api) = api {
        api.begin(&mut o);
    } else {
        o.push_str("__attribute__((hot)) int main(int argc, char **argv) {\n  tsn2_gc_stack_base(__builtin_frame_address(0));\n");
    }
    let pins = crate::pins::main_c();
    let grp = group_inits(&[&o, &pins]);
    o.push_str(&grp);
    // GC roots: module variables (the tagged ones: the others hold unboxed numbers / booleans) and the function-object caches
    o.push_str(if api.is_some() { "  tsn2_start(0, NULL);\n" } else { "  tsn2_start(argc, argv);\n" });
    // the built-ins the code relies on (src/pins.rs), before any module runs
    o.push_str(&pins);
    if esm {
        o.push_str("  tsn2_esm = true;\n");
    }
    o.extend(si.iter().map(|i| statics::call(*i)));
    if let Some(api) = api {
        api.register(&mut o);
    }
    run_inits(&mut o, inits, api.is_some());
    o
}

/// `TSN_V2_OPT` has ckeys: computed-key reads go through the closed-world check (rt/tsn2_closed.h)
fn ckeys() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| crate::predict::Opts::parse(&std::env::var("TSN_V2_OPT").unwrap_or_default()).is_ok_and(|p| p.ckeys))
}

/// opt `seal` (rt/tsn2_closed.h `tsn2_seal_write`, src/predict_seal.rs)
fn seal() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| crate::predict::Opts::parse(&std::env::var("TSN_V2_OPT").unwrap_or_default()).is_ok_and(|p| p.seal))
}
/// a C string literal of `s`'s UTF-8 bytes
fn c_bytes(s: &str) -> String {
    let mut o = String::from("\"");
    for b in s.bytes() {
        if b.is_ascii_graphic() && b != b'"' && b != b'\\' && b != b'?' || b == b' ' {
            o.push(b as char);
        } else {
            let _ = write!(o, "\\{b:03o}");
        }
    }
    o.push('"');
    o
}

static LIB_INITS: std::sync::Mutex<Option<rustc_hash::FxHashSet<DeclId>>> = std::sync::Mutex::new(None);
/// the module inits of the runtime's own modules (lib/): the closed-world check is off while they run
pub fn set_lib_inits(s: rustc_hash::FxHashSet<DeclId>) {
    *LIB_INITS.lock().unwrap() = Some(s);
}
static ASYNC_INITS: std::sync::Mutex<Option<rustc_hash::FxHashSet<DeclId>>> = std::sync::Mutex::new(None);
/// module inits whose body has top-level await (async functions returning a Promise)
pub fn set_async_inits(s: rustc_hash::FxHashSet<DeclId>) {
    *ASYNC_INITS.lock().unwrap() = Some(s);
}

/// The end of `main` (also split emission's main.c): the module inits in evaluation order, then the event loop.
fn run_inits(o: &mut String, inits: &[DeclId], embedded: bool) {
    // the closed-world assumption is checked at run time (rt/tsn2_closed.h, predict_inh.rs `proto_free`): from the first
    // module of the program on (the built-in global objects marked then), not while a runtime module's init runs
    let lib = LIB_INITS.lock().unwrap().clone().unwrap_or_default();
    let async_inits = ASYNC_INITS.lock().unwrap().clone().unwrap_or_default();
    if ckeys() {
        o.push_str("  tsn2_cw_ck = true;\n");
    }
    // the sealed built-ins: the exception table (src/predict_seal.rs), "=X.k" / "dX.prototype.k"
    let seal = seal();
    if seal {
        o.push_str("  static const char *const tsn2_seal_tab[] = {");
        for e in crate::predict::seal::table() {
            let _ = write!(o, "{}, ", c_bytes(&e));
        }
        o.push_str("NULL};\n  tsn2_sealon = true; tsn2_seal_started = true; tsn2_seal_exc = tsn2_seal_tab;\n");
    }
    let mut first = true;
    // the module-init census (rt/tsn2_acccnt.h TSN2_ACCINIT): the boundaries
    let ain = super::acccount::init_on();
    if ain {
        o.push_str("  tsn2_ain_boundary(0);\n");
    }
    let has_imported_tla = inits.len() > 1 && inits[..inits.len() - 1].iter().any(|i| async_inits.contains(i));
    if has_imported_tla {
        o.push_str("  static const TsnModInit2 tsn2_inits[] = {\n");
        let cw_active = seal || ckeys();
        for &i in inits {
            let mut fl = 0u8;
            if async_inits.contains(&i) {
                fl |= 1;
            }
            if cw_active {
                fl |= 16;
                if lib.contains(&i) {
                    fl |= 2;
                } else if seal {
                    if std::mem::take(&mut first) {
                        fl |= 4;
                    }
                } else {
                    fl |= 8;
                }
            }
            let _ = writeln!(o, "    {{ {}, {fl} }},", fname(i));
        }
        let _ = writeln!(o, "  }};\n  tsn2_tla_main = tsn2_run_inits(tsn2_inits, {});", inits.len());
    } else {
        for (n, &i) in inits.iter().enumerate() {
            if ain && n + 1 == inits.len() {
                o.push_str("  tsn2_ain_boundary(1);\n");
            }
            if seal {
                // (the built-in global objects: the values of the global object's keys when the program's first module starts)
                o.push_str(if lib.contains(&i) { "  tsn2_cw_on = false;\n" } else if std::mem::take(&mut first) { "  tsn2_seal_start(); tsn2_cw_on = true;\n" } else { "  tsn2_cw_on = true;\n" });
            } else if ckeys() {
                o.push_str(if lib.contains(&i) { "  tsn2_cw_on = false;\n" } else { "  tsn2_cw_gmark_all(); tsn2_cw_on = true;\n" });
            }
            // (the last module's result: its top-level-await promise, tsn2_tla_exit)
            let _ = writeln!(o, "  tsn2_tla_main = {}(NULL, TSN2_UNDEF, TSN2_UNDEF);", fname(i));
            if embedded {
                o.push_str("  if (tsn2_pend) return tsn2_embed_exception(true);\n");
            } else {
                o.push_str("  if (tsn2_pend) tsn2_uncaught();\n");
            }
        }
    }
    if ain {
        o.push_str("  tsn2_ain_boundary(2);\n");
    }
    if embedded {
        o.push_str("  return tsn2_embed_ready();\n}\n");
    } else {
        o.push_str("  return tsn2_exit();\n}\n");
    }
}

fn params(f: &LFunc) -> String {
    ["TsnV *env".to_string(), "TsnV this_".to_string(), "TsnV nt_".to_string()].into_iter().chain(f.ptys.iter().enumerate().map(|(i, t)| format!("{} a{i}", cty(*t)))).collect::<Vec<_>>().join(", ")
}

/// a [[Call]] argument (TsnV) in a direct-entry parameter representation (proven by the predictions)
fn unbox_arg(t: LTy, a: &str) -> String {
    match t {
        LTy::V => a.to_string(),
        LTy::F64 => format!("TSN2_UNBOX_F64({a})"),
        LTy::I32 => format!("(int32_t)TSN2_UNBOX_F64({a})"),
        LTy::I64 => format!("(int64_t)TSN2_UNBOX_F64({a})"),
        LTy::Bool => format!("TSN2_UNBOX_BOOL({a})"),
        LTy::Cell => unreachable!(),
    }
}
fn box_ret(t: LTy, e: &str) -> String {
    match t {
        LTy::V => e.to_string(),
        LTy::F64 => format!("tsn2_numr({e})"),
        LTy::I32 | LTy::I64 => format!("tsn2_numr((double){e})"),
        LTy::Bool => format!("tsn2_bool({e})"),
        LTy::Cell => unreachable!(),
    }
}

/// [[Call]] entry: missing arguments are undefined, extra ones are dropped. [[Construct]] entry of constructors.
fn entry(o: &mut String, f: &LFunc) {
    // a rest parameter (the last one) gets the arguments from its position on as an array. The fixed arguments arrive as
    // TsnV and are brought to the direct entry's representations (proven by the predictions).
    let nfixed = if f.rest { f.nparams - 1 } else { f.nparams };
    let fx: String = (0..nfixed).map(|i| format!(", {}", unbox_arg(f.ptys[i as usize], &format!("(argc > {i} ? argv[{i}] : TSN2_UNDEF)")))).collect();
    // (an array only read: in this entry's C frame, up to 8 arguments; lir.rs rest_local)
    let (rest_decl, rest_arg) = match (f.rest, f.rest_local) {
        (true, true) => (format!(" TSN2_STK_DECL(r_, 12); TsnV rest_ = tsn2_rest_args_stk(argc, argv, {nfixed}, skr_);"), ", rest_"),
        (true, false) => (format!(" TsnV rest_ = tsn2_rest_args(argc, argv, {nfixed});"), ", rest_"),
        _ => (String::new(), ""),
    };
    let (e, fnm, c) = (ename(f.id), fname(f.id), cname(f.id));
    let bx = |call: String| box_ret(f.rty, &call);
    match f.kind {
        FnKind::ClassBase | FnKind::ClassDerived | FnKind::ClassDerivedDefault => {
            // [[Call]] of a class: delegates to shared cold helper tsn2_e_class while keeping each class's unique e_<id>
            // address for Function.prototype.toString (rt/tsn2_entry.h).
            let _ = writeln!(o, "TSN2_UFN TsnV {e}(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv) {{ (void)this_; (void)argv; (void)argc; return tsn2_e_class(self); }}\n");
        }
        _ if f.rest => {
            let _ = writeln!(o, "TSN2_UFN TsnV {e}(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv) {{ (void)argv; (void)argc;{rest_decl} return {}; }}\n", bx(format!("{fnm}(self ? self->env : NULL, this_, TSN2_UNDEF{fx}{rest_arg})")));
        }
        _ if entry_shared::shared(o, f) => {}
        _ => {
            let _ = writeln!(o, "TSN2_UFN TsnV {e}(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv) {{ (void)argv; (void)argc; return {}; }}\n", bx(format!("{fnm}(self ? self->env : NULL, this_, TSN2_UNDEF{fx})")));
        }
    }
    // [[Construct]] entries
    let pre = format!("TSN2_UFN TsnV {c}(TsnFn2 *self, int argc, const TsnV *argv, TsnV nt_) {{ (void)argv; (void)argc; TsnV this_ = TSN2_UNDEF;");
    match f.kind {
        // this = OrdinaryCreateFromConstructor(newTarget); an object result wins
        FnKind::Normal if plain_ctor(f) => {}
        FnKind::Normal | FnKind::ClassBase => {
            let _ = writeln!(o, "{pre} this_ = tsn2_ordinary_create(nt_);{rest_decl} TsnV r = {}; return tsn2_isobj(r) ? r : this_; }}\n", bx(format!("{fnm}(self->env, this_, nt_{fx}{rest_arg})")));
        }
        // this is bound by super() inside; the body returns the result (DerivedResult / CheckThis)
        FnKind::ClassDerived => {
            let _ = writeln!(o, "{pre}{rest_decl} return {}; }}\n", bx(format!("{fnm}(self->env, TSN2_UNDEF, nt_{fx}{rest_arg})")));
        }
        // constructor(...args) { super(...args); } then the field initializers (the body) on this; not when super() threw
        FnKind::ClassDerivedDefault => {
            let _ = writeln!(o, "{pre} this_ = tsn2_super_construct(self, argc, argv, nt_); if (tsn2_pend) return TSN2_UNDEF; {fnm}(self->env, this_, nt_); return this_; }}\n");
        }
        _ => {}
    }
}

fn func(o0: &mut String, f: &LFunc, strs: &Strings) {
    // the function's text, then its position table in front of it (emit_c_srcpos.rs)
    let mut body = String::new();
    func_text(&mut body, f, strs);
    srcpos::table(o0, f, &body);
}

/// In tree recursion, at least half the calls are leaves if each internal
/// node makes two or more recursive calls. Favor the cheap return so the
/// C compiler can delay saving registers until the other arm.
fn recursive_base(id: DeclId, ptys: &[LTy], rty: LTy, yes: &LBlock, no: &LBlock) -> Option<bool> {
    use super::lir_opt::OOp;
    // Register saves depend on the calling convention. The hint can slow down
    // the same recurrence with a floating-point argument.
    if ptys != [LTy::I32] || rty != LTy::F64 {
        return None;
    }
    if !matches!(yes.term, LTerm::Return(_)) || !matches!(no.term, LTerm::Return(_)) {
        return None;
    }
    let leaf = |b: &LBlock| b.insts.iter().all(|i| matches!(i.op,
        LOp::ConstF64(_) | LOp::ConstBool(_) | LOp::ConstNull | LOp::ConstUndef |
        LOp::BoxF64(_) | LOp::BoxBool(_) | LOp::Opt(OOp::Conv(..) | OOp::ConstI32(_))
    ));
    let (base, other) = if leaf(yes) {
        (true, no)
    } else if leaf(no) {
        (false, yes)
    } else {
        return None;
    };
    let mut calls = 0;
    for i in &other.insts {
        if matches!(i.exc, LExc::To(..)) {
            return None;
        }
        if matches!(i.op, LOp::CallDirect(d, _) | LOp::Opt(OOp::Call { d, .. }) if d == id) {
            calls += 1;
        }
    }
    (calls >= 2).then_some(base)
}

fn func_text(o: &mut String, f: &LFunc, strs: &Strings) {
    if f.hint.as_ref().is_some_and(|h| !h.4 || super::predict::pspec::count()) {
        // the hint counters' report (TSN2_HINT_STATS)
        let id = format!("{:016x}", f.id.0);
        let _ = writeln!(
            o,
            "static uint64_t hh_{id}[2]; static void hs_{id}(void) {{ if (getenv(\"TSN2_HINT_STATS\")) fprintf(stderr, \"v2 hint %s: %llu specialized, %llu generic\\n\", {}, (unsigned long long)hh_{id}[0], (unsigned long long)hh_{id}[1]); }}",
            c_str(&f.name)
        );
    }
    for n in 0..f.nsites {
        let _ = writeln!(o, "static TsnIC2 ic{} TSN2_ICSEC; static TsnHC2 *lit{} TSN2_ICSEC;", site(f, n), site(f, n));
    }
    exc::fnsym(o, f);
    let fr = emit_gc::frame(f);
    let cold = cold::Cold::new(f);
    let mut seen = rustc_hash::FxHashSet::default();
    let mut seen_skc = rustc_hash::FxHashSet::default();
    let mut seen_hkc = rustc_hash::FxHashSet::default();
    for (bi, b) in f.blocks.iter().enumerate() {
        let is_hot = cold.hot(bi);
        let in_hot = is_hot || (f.loop_callee && !cold.is_once());
        for i in &b.insts {
            if let LOp::GetElemV(_, k) = i.op
                && fr.modkey[k as usize]
                && seen.insert(k)
            {
                let _ = writeln!(o, "static TsnPICK2 {};", modkey_pic(f, k));
            }
            if is_hot
                && let LOp::SetElemV(_, k, _) = i.op
                && !fr.boxed[k as usize]
                && seen_skc.insert(i.dst)
            {
                let _ = writeln!(o, "static TsnSetKC2 *skc_{:016x}_{} TSN2_ICSEC;", f.id.0, i.dst);
            }
            if in_hot && matches!(i.op, LOp::VRel(BinOp::In, _, _)) && seen_hkc.insert(i.dst) {
                let _ = writeln!(o, "static TsnHasKC2 *hkc_{:016x}_{} TSN2_ICSEC;", f.id.0, i.dst);
            }
        }
    }
    let sites = sited::Sites::new(f);
    o.push_str(&super::lir_opt::decls(f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| if let LOp::Opt(op) = &i.op { Some(op) } else { None }), &|n| site(f, n), &|n| !sites.has(n)));
    sites.names(o, f);
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        if let LOp::RegExpLit(n, ..) = i.op {
            let _ = writeln!(o, "static TsnRegLit2 rl{};", site(f, n));
        }
    }
    // generators / async functions: a resumable body over a frame (emit_c_exc.rs)
    let m = exc::Machine::new(f);
    match &m {
        Some(m) => m.head(o, f, &fr),
        None => {
            match f.rcon.as_ref().filter(|_| rcon_split()) {
                // a receiver contract's entry as a function of its own (the check, then the clone), the generic body
                // after a failed check as another, cold (optimized for size, out of line): callers may inline the entry
                // without copying the generic body
                Some(r) => {
                    // (named as a resumable body, r_<id>, which a function with a receiver contract never has: a backtrace
                    // shows the entry and this one as one frame, rt/tsn2_stack.h tsn2_bt_format)
                    let g = format!("r_{:016x}", f.id.0);
                    let _ = writeln!(o, "static __attribute__((cold, noinline)) {} {g}({});", cty(f.rty), params(f));
                    let _ = writeln!(o, "TSN2_UFN {}{} {}({}) {{ // {} (receiver contract entry)", cold::attr(f), cty(f.rty), fname(f.id), params(f), cmt(&f.name));
                    rcon_entry(o, f, r, &fr, Some(&g));
                    let _ = writeln!(o, "}}\nstatic __attribute__((cold, noinline)) {} {g}({}) {{ // {} (generic)", cty(f.rty), params(f), cmt(&f.name));
                }
                None => {
                    let _ = writeln!(o, "TSN2_UFN {}{} {}({}) {{ // {}", cold::attr(f), cty(f.rty), fname(f.id), params(f), cmt(&f.name));
                }
            }
            o.push_str(&fr.prologue());
            for (v, t) in f.tys.iter().enumerate() {
                if fr.names[v].starts_with('v') {
                    let _ = writeln!(o, "  {} v{v};", cty(*t));
                }
            }
            o.push_str(super::esccount::enter());
        }
    }
    // objects on the C stack (src/mir_escape.rs; never in a resumable body: the analysis skips generators / async)
    let (sk, sks) = super::lir_opt::stack_decls(f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| if let LOp::Opt(op) = &i.op { Some(op) } else { None }));
    assert!(sks.is_empty() || m.is_none(), "v2: a stack object in a resumable body");
    o.push_str(&sk);
    // BigInt temporaries (src/lir_big.rs): the frame buffer of each defining instruction
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        if matches!(&i.op, LOp::Rt(n, _) if super::lir_big::takes_buf(n)) {
            assert!(m.is_none(), "v2: a BigInt temporary in a resumable body");
            let _ = writeln!(o, "  TSN2_BIGT_DECL(bt{});", i.dst);
        }
    }
    for (n, t) in f.locals.iter().enumerate() {
        // tagged locals live in the frame (rooted); the others are C locals
        if fr.local(n as u32).starts_with('l') {
            let _ = writeln!(o, "  {} l{n};", cty(*t));
        }
    }
    exc::exit_decl(o, f);
    if m.is_none() {
        o.push_str(&super::acccount::entry(f));
    }
    if let Some((clone, kinds, ptys, rty, auto)) = &f.hint {
        hint_entry(o, f, *clone, kinds, ptys, *rty, *auto && !super::predict::pspec::count());
    }
    if let Some(r) = f.rcon.as_ref().filter(|_| m.is_some() || !rcon_split()) {
        rcon_entry(o, f, r, &fr, None);
    }
    // fast copies of the innermost loops (emit_c_fast.rs; not in resumable bodies)
    let sw = switch::Switches::new(f);
    let fast = m.is_none() && !super::acccount::on() && !super::acccount::guard_on() && !super::esccount::on();
    let fl = if fast { fast::plan(f, &fr, strs, &sw) } else { Default::default() };
    let pairs = if fast { fl.str_pairs(f, &fr, &cold) } else { Default::default() };
    let fields = if fast && group_fields_on() && !dispatch::enabled() {
        fields::plan(f, &fr, strs, &cold, &fl, &sw)
    } else { Default::default() };
    o.push_str(&fl.decls);
    o.push_str(&fl.entry);
    let mut copy_uses = None;
    for (bi, b) in f.blocks.iter().enumerate() {
        let _ = writeln!(o, "b{bi}:;");
        let mut tested = None;
        let mut copied = None;
        for (j, i) in b.insts.iter().enumerate() {
            // Fast loops already specialize these reads. Avoid growing their slow path.
            let fallback = fl.side(o, bi, j);
            if let Some(copy) = fields.before.get(&i.dst) {
                o.push_str(copy);
            }
            if let Some(guard) = pairs.before.get(&i.dst) {
                o.push_str(guard);
            }
            if fast && !fallback && cold.hot(bi)
                && let LOp::Opt(super::lir_opt::OOp::TaGet(a, k, ek @ 0..=6, 0)) = i.op
                && let Some(next) = b.insts.get(j + 1)
                && matches!(next.op, LOp::TruthyV(x) if x == i.dst)
            {
                tested = ta_test(o, f.tys[k as usize], &fr, (a, k, ek), i.dst, next.dst);
            }
            if fast && !fallback && (cold.hot(bi) || !cold.is_once())
                && matches!(i.op, LOp::Opt(super::lir_opt::OOp::TaGet(..)))
            {
                copied = fl.ta_copy(o, f, &fr, bi, j, &mut copy_uses);
            }
            if exc::type_chk(o, f, &fr, i) {
                continue;
            }
            o.push_str(&super::acccount::count(f, strs, bi, j, i, &|v| fr.v(v).to_string(), &|n| site(f, n), &kname));
            o.push_str(super::acccount::guard(i));
            o.push_str(&super::esccount::before(f, strs, &b.insts[..j], i, m.is_some(), &|v| fr.v(v).to_string()));
            let at = o.len();
            let e = cold.inst(i, bi);
            inst_c(o, f, &fr, strs, &e, cold.hot(bi), !cold.hot(bi) && cold.is_once());
            cold.outline(o, at, bi);
            exc::check(o, f, &fr, i, &|k| sites.records(&e.op, k, cold.hot(bi), strs));
            o.push_str(&super::acccount::tag(f, strs, i, &|v| fr.v(v).to_string()));
            o.push_str(&super::esccount::after(f, i, &|v| fr.v(v).to_string()));
            if pairs.after.contains(&i.dst) {
                let _ = writeln!(o, "sp{}:;", i.dst);
            }
            if fields.after.contains(&i.dst) {
                let _ = writeln!(o, "gf_done{}:;", i.dst);
            }
            if copied == Some(i.dst) {
                let _ = writeln!(o, "tc{}:;", i.dst);
                copied = None;
            }
            if tested == Some(i.dst) {
                let _ = writeln!(o, "tt{}:;", i.dst);
                tested = None;
            }
        }
        fl.side(o, bi, b.insts.len());
        match &b.term {
            LTerm::Jump(t, args) => {
                let _ = writeln!(o, "  {}{}goto {};", copies(f, &fr, *t, args), fl.backedge(bi as u32), fl.lab(*t));
            }
            LTerm::Branch(..) if sw.has(bi as u32) => {
                let _ = writeln!(o, "  {}", sw.term(f, &fr, bi as u32, &|t, a| format!("{}goto {};", copies(f, &fr, t, a), fl.lab(t))));
            }
            LTerm::Branch(c, t, ta, e, ea) => {
                // AGO `@likely` / `@unlikely` at the condition's line (src/heat.rs)
                let likely = b.insts.iter().rev().filter(|i| i.src != u32::MAX).find_map(|i| super::heat::likely_at(f.id, i.src));
                let cond = if let Some(l) = likely {
                    format!("__builtin_expect(!!({}), {})", fr.v(*c), l as u8)
                } else if bi == 0 && fast && !f.is_init && super::heat::on("expect")
                    && let Some(l) = recursive_base(f.id, &f.ptys, f.rty, &f.blocks[*t as usize], &f.blocks[*e as usize])
                    && !super::heat::has_inner(f.id)
                {
                    format!("TSN2_RECURSIVE_BASE({}, {})", fr.v(*c), l as u8)
                } else {
                    fr.v(*c).to_string()
                };
                let _ = writeln!(o, "  if ({cond}) {{ {}goto {}; }} else {{ {}goto {}; }}", copies(f, &fr, *t, ta), fl.lab(*t), copies(f, &fr, *e, ea), fl.lab(*e));
            }
            LTerm::Return(v) => {
                if f.rty == LTy::V {
                    for n in &sks {
                        let _ = writeln!(o, "  TSN2_STK_RET({}, sk{n}, sk{n} + sizeof sk{n} / 8);", fr.v(*v));
                    }
                }
                let _ = writeln!(o, "  return {};", fr.v(*v));
            }
            LTerm::Unreachable => {
                let _ = writeln!(o, "  __builtin_unreachable();");
            }
            LTerm::Throw(v, e, off) => exc::throw(o, f, &fr, *v, e, *off),
            LTerm::Yield(v, r) | LTerm::Await(v, r) => m.as_ref().expect("suspension outside a generator / async function").suspend(o, f, &fr, *v, *r, matches!(b.term, LTerm::Await(..))),
        }
    }
    o.push_str(&fl.text);
    exc::exit_label(o, f);
    o.push_str("}\n\n");
    if let Some(m) = &m {
        m.entry(o, f);
    }
}

/// An in-bounds integer TypedArray element is truthy iff nonzero. Keep both SSA
/// results (the C compiler drops an unused box), and leave both original
/// instructions in place for failed guards, exceptions and fast-loop exits.
fn ta_test(o: &mut String, ty: LTy, fr: &emit_gc::Frame, (a, k, ek): (LVal, LVal, u32), elem: LVal, test: LVal) -> Option<LVal> {
    let key = fr.v(k);
    let guard = match ty {
        LTy::I32 | LTy::I64 => format!("(j_ = {key}, 1)"),
        LTy::F64 => format!("tsn2p_index_of({key}, &j_)"),
        LTy::V => format!("tsn2_isnum({key}) && tsn2p_index_of(tsn2_d({key}), &j_)"),
        _ => return None,
    };
    let obj = fr.v(a);
    let _ = writeln!(o, "  {{ int64_t j_; if (__builtin_expect(!tsn2_pend && {guard} && tsn2p_is_ta({obj}, {ek}) && (uint64_t)j_ < tsn2_ta({obj})->len, 1)) {{");
    let _ = writeln!(o, "    int64_t n_ = tsn2p_tali(tsn2_ta_ptr(tsn2_ta({obj})), j_, {ek}); {} = tsn2_numr((double)n_); {} = n_ != 0; goto tt{test}; }} }}", fr.v(elem), fr.v(test));
    Some(test)
}

/// One instruction's C statement (without its pending-exception check).
fn inst_c(o: &mut String, f: &LFunc, fr: &emit_gc::Frame, strs: &Strings, i: &LInst, hot: bool, cold_once: bool) {
    let e = match &i.op {
        // prediction-driven specializations (lir_opt.rs): a statement leaves undefined in its value
        LOp::Opt(op) => {
            let (e, stmt) = super::lir_opt::emit(op, &|v| fr.v(v).to_string(), &|n| fr.local(n).to_string(), &|n| site(f, n), &|k| kname(&strs.list[k as usize]), &|k| strs.list[k as usize].to_string(), &|d| fname(d), &|v| fr.needs_wb(v), &|v| fr.boxed[v as usize]);
            if stmt { format!("(({{ {e}; }}), TSN2_UNDEF)") } else { e }
        }
        LOp::Rt(name, args) if super::lir_big::takes_buf(name) => format!("{name}({}, bt{})", args.iter().map(|a| fr.v(*a).to_string()).collect::<Vec<_>>().join(", "), i.dst),
        LOp::Rt("tsn2_iter_close", a) if a.len() == 1 && (hot || (f.loop_callee && !cold_once)) => format!("tsn2p_iter_close({})", fr.v(a[0])),
        LOp::NewArr(vs) if vs.is_empty() && is_pushed_empty_arr(f, strs, i.dst) => "tsn2_new_arr4()".to_string(),
        LOp::SetElemV(ov, k, x) if !fr.boxed[*k as usize] && hot => format!("tsn2p_set_elemv_k({}, {}, {}, &skc_{:016x}_{})", fr.v(*ov), fr.v(*k), fr.v(*x), f.id.0, i.dst),
        LOp::SetElemV(ov, k, x) if !fr.boxed[*k as usize] && cold_once => format!("tsn2_set_elem{}({}, {}, {})", if fr.needs_wb(*x) { "_wb" } else { "" }, fr.v(*ov), fr.v(*k), fr.v(*x)),
        LOp::VRel(BinOp::In, a, b) if hot || (f.loop_callee && !cold_once) => format!("tsn2p_has_kc({}, {}, &hkc_{:016x}_{})", fr.v(*b), fr.v(*a), f.id.0, i.dst),
        _ => exc::op_expr(f, fr, strs, i).unwrap_or_else(|| expr(f, fr, strs, &i.op)),
    };
    let e = unused_variant(f, strs, i, e);
    let e = dispatch::expr(f, fr, strs, i, &e).unwrap_or(e);
    let d = fr.v(i.dst);
    let pos = exc::pos(f, i);
    match &i.op {
        LOp::StoreMod(..) | LOp::ConsoleLog(_) | LOp::SetIC(..) | LOp::SetElemV(..) | LOp::StoreCell(..) => {
            let _ = writeln!(o, "  {pos}{e}; {d} = TSN2_UNDEF;");
        }
        _ => {
            let _ = writeln!(o, "  {pos}{d} = {e};");
        }
    }
}

/// Methods with a variant for a call whose result is not used: the built-in skips the result it would build (rt:
/// tsn2_call_method_u / tsn2p_callm_u dispatch on the method found; anything else is called as before). `x.splice(i, n);`
/// builds no array of the removed elements, `a.map(f);` none of f's results (as forEach, when the array is a plain one).
const UNUSED_KEYS: &[&str] = &["splice", "map"];

/// The call `e` of instruction `i` with its result-unused variant when its value is never read.
fn unused_variant(f: &LFunc, strs: &Strings, i: &LInst, e: String) -> String {
    let (from, to) = match &i.op {
        LOp::CallMethodIC(_, _, k, _) if UNUSED_KEYS.contains(&strs.list[*k as usize].as_str()) => ("tsn2_call_method(", "tsn2_call_method_u("),
        LOp::Opt(super::lir_opt::OOp::CallM(_, _, k, _)) if UNUSED_KEYS.contains(&strs.list[*k as usize].as_str()) => ("tsn2p_callm(", "tsn2p_callm_u("),
        _ => return e,
    };
    if !e.contains(from) || exc::reads(f).contains(&i.dst) {
        return e;
    }
    e.replacen(from, to, 1)
}

/// AGO hint entry check: when every hinted parameter has a hinted kind, call the clone specialized for them. Counters print to
/// stderr at exit when TSN2_HINT_STATS is set (never on stdout).
fn hint_entry(o: &mut String, f: &LFunc, clone: DeclId, kinds: &[u8], ptys: &[LTy], rty: LTy, quiet: bool) {
    use super::predict::{P_BOOL, P_I32, P_NULL, P_NUM, P_STR, P_UNDEF};
    let mut conds = Vec::new();
    for (i, &k) in kinds.iter().enumerate() {
        let a = format!("a{i}");
        if k == P_I32 {
            // a number whose value is an int32 (predict_pspec.rs)
            match f.ptys[i] {
                LTy::V => conds.push(format!("(tsn2_isnum({a}) && tsn2p_is_i32(tsn2_d({a})))")),
                LTy::F64 => conds.push(format!("tsn2p_is_i32({a})")),
                _ => {}
            }
            continue;
        }
        if k == 0 || f.ptys[i] != LTy::V {
            continue;
        }
        let mut alt = Vec::new();
        if k & P_NUM != 0 {
            alt.push(format!("tsn2_isnum({a})"));
        }
        if k & P_BOOL != 0 {
            alt.push(format!("({a} == TSN2_TRUE || {a} == TSN2_FALSE)"));
        }
        if k & P_STR != 0 {
            alt.push(format!("tsn2_isstr({a})"));
        }
        if k & P_UNDEF != 0 {
            alt.push(format!("{a} == TSN2_UNDEF"));
        }
        if k & P_NULL != 0 {
            alt.push(format!("{a} == TSN2_NULL"));
        }
        conds.push(format!("({})", alt.join(" || ")));
    }
    let args: Vec<String> = ptys
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            let a = format!("a{i}");
            match (f.ptys[i], t) {
                (x, y) if x == y => a,
                (LTy::V, t) => unbox_arg(t, &a),
                (from, to) => format!("({})({a}) /* {from:?} */", cty(to)),
            }
        })
        .collect();
    let call = format!("{}(env, this_, nt_{}{})", fname(clone), if args.is_empty() { "" } else { ", " }, args.join(", "));
    let ret = match (rty, f.rty) {
        (x, y) if x == y => call,
        (from, LTy::V) => box_ret(from, &call),
        (_, to) => format!("({}){call}", cty(to)),
    };
    let cond = if conds.is_empty() { "1".to_string() } else { conds.join(" && ") };
    if quiet {
        let _ = writeln!(o, "  if (__builtin_expect({cond}, 1)) return {ret};");
        return;
    }
    let id = format!("{:016x}", f.id.0);
    let _ = writeln!(o, "  static bool hr_{id};");
    let _ = writeln!(o, "  if (!hr_{id}) {{ hr_{id} = true; atexit(hs_{id}); }}");
    // the generic body after a failed guard: behind a cold call, so gcc lays it out (and partitions it) as unlikely (AGO rule:
    // a hot function's generic body is cold; docs/ago-v2.md)
    let _ = writeln!(o, "  if (__builtin_expect({cond}, 1)) {{ hh_{id}[0]++; return {ret}; }}\n  hh_{id}[1]++; tsn2_ago_miss();");
}

/// Receiver-contract entry (predict_rcon.rs): when every receiver has its layout and methods (rt/tsn2_contract.h
/// TSN2_RCON_OK, cached per hidden class and prototype epoch), the clone runs; else the body below (generic, cold).
/// TSN_V2_RCON_COUNT: run counters printed at exit.
fn rcon_entry(o: &mut String, f: &LFunc, r: &super::predict::rcon::Rcon, fr: &emit_gc::Frame, generic: Option<&str>) {
    let q = |x: &str| c_str(x);
    let mut conds = Vec::new();
    for (j, rv) in r.recv.iter().enumerate() {
        let x = if rv.at == super::predict::rcon::THIS { "this_".to_string() } else { format!("a{}", rv.at) };
        let mut ks: Vec<String> = Vec::new();
        let mut wr = String::new();
        let mut pv: Vec<String> = Vec::new();
        for (k, &w) in rv.keys.iter().zip(&rv.writes) {
            match k.strip_prefix('\u{1}') {
                Some(e) => {
                    ks.push("NULL".into());
                    match e.parse::<u32>() {
                        Ok(e) => {
                            pv.push(format!("*{}", fr.env(e)));
                            wr.push('c');
                        }
                        Err(_) => wr.push('u'),
                    }
                }
                None => {
                    ks.push(q(k));
                    wr.push(if w { 'w' } else { 'r' });
                }
            }
        }
        let ms: Vec<String> = rv.methods.iter().map(|(k, _)| q(k)).collect();
        let es: Vec<String> = rv.methods.iter().map(|(_, d)| format!("(TsnCode2)e_{:016x}", d.0)).collect();
        let mut arr = |t: &str, n: String, xs: &[String]| if xs.is_empty() { "NULL".to_string() } else { let _ = writeln!(o, "  static const {t} {n}[] = {{{}}};", xs.join(", ")); n };
        let kn = arr("char *const", format!("rk{j}_"), &ks);
        let mn = arr("char *const", format!("rm{j}_"), &ms);
        let en = arr("TsnCode2", format!("re{j}_"), &es);
        let _ = writeln!(o, "  static TsnRcon2 rc{j}_; static const TsnCtr2 rd{j}_ = {{{}, 1, {}, {}, \"{wr}\", {kn}, {mn}, {en}}};", q(&f.name), ks.len(), ms.len());
        let pva = if pv.is_empty() { "NULL".to_string() } else { format!("(const TsnV[]){{{}}}", pv.join(", ")) };
        conds.push(format!("TSN2_RCON_OK({x}, &rc{j}_, &rd{j}_, {pva})"));
    }
    let args: String = (0..f.ptys.len()).map(|i| format!(", a{i}")).collect();
    let call = format!("{}(env, this_, nt_{args})", fname(r.id));
    let mut cond = conds.join(" && ");
    if r.trusted {
        // (new.target TSN2_TRUE: a caller whose check covered this one, lir_contract.rs `finish`)
        cond = format!("nt_ == TSN2_TRUE || ({cond})");
    }
    if r.count {
        let _ = writeln!(o, "  static uint64_t rh_[2]; static bool rr_; if (!rr_) {{ rr_ = true; tsn2_rcon_report({}, rh_); }}", q(&f.name));
        let _ = writeln!(o, "  if ({cond}) {{ rh_[0]++; return {call}; }} rh_[1]++;");
        if let Some(g) = generic {
            let _ = writeln!(o, "  return {g}(env, this_, nt_{args});");
        }
    } else if let Some(g) = generic {
        let _ = writeln!(o, "  if (__builtin_expect({cond}, 1)) return {call};\n  return {g}(env, this_, nt_{args});");
    } else {
        // (the generic body after a failed check: behind a cold call, as hint_entry's)
        let _ = writeln!(o, "  if (__builtin_expect({cond}, 1)) return {call};\n  tsn2_ago_miss();");
    }
}

/// The receiver-contract entry and the generic body as two C functions (`TSN_V2_RCON_SPLIT=0` / `rcon_split=0`: one, the
/// generic body behind a cold call)
pub(super) fn rcon_split() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        let opt = std::env::var("TSN_V2_OPT").unwrap_or_default();
        let v = std::env::var("TSN_V2_RCON_SPLIT").ok().or_else(|| opt.split(',').find_map(|t| t.trim().strip_prefix("rcon_split=").map(str::to_string)));
        v.as_deref() != Some("0")
    })
}

/// Parallel copy of jump arguments into the target block's parameters.
/// The emitter and optimizations crossing an edge share this pairing.
#[derive(Clone, Copy)]
struct EdgeCopies<'a> {
    params: &'a [LVal],
    args: &'a [LVal],
}

impl<'a> EdgeCopies<'a> {
    fn pairs(self) -> impl Iterator<Item = (LVal, LVal)> + 'a {
        assert_eq!(self.params.len(), self.args.len());
        self.params.iter().copied().zip(self.args.iter().copied())
    }

    /// One lookup only. All right-hand sides refer to the pre-edge state.
    fn source_after(self, v: LVal) -> LVal {
        self.pairs().find_map(|(dst, src)| (dst == v).then_some(src)).unwrap_or(v)
    }
}

fn copies(f: &LFunc, fr: &emit_gc::Frame, target: u32, args: &[LVal]) -> String {
    let edge = EdgeCopies { params: &f.blocks[target as usize].params, args };
    if args.is_empty() {
        return String::new();
    }
    let mut s = String::from("{ ");
    for (i, (p, a)) in edge.pairs().enumerate() {
        let _ = write!(s, "{} t{i} = {}; ", cty(f.tys[p as usize]), fr.v(a));
    }
    for (i, (p, _)) in edge.pairs().enumerate() {
        let _ = write!(s, "{} = t{i}; ", fr.v(p));
    }
    s.push_str("} ");
    s
}

/// `a op b` where exactly one operand is a double boxed (LOp::BoxF64) for it: (the double, the other value, whether the double
/// is the right operand). The double's C variable still holds it at the use: its definition dominates the box, which dominates
/// the use, and C variables are not shared between values.
fn mixed(fr: &emit_gc::Frame, a: LVal, b: LVal) -> Option<(LVal, LVal, bool)> {
    // (the BoxF64 sources come with the function's frame: a cache keyed by the LFunc's address gave another function's
    // sources to a later LFunc at the same address, so the C depended on allocation and thread timing)
    let src = |x: LVal| fr.box_src.get(x as usize).copied().filter(|&s| s != u32::MAX);
    match (src(a), src(b)) {
        (Some(x), None) => Some((x, b, false)),
        (None, Some(y)) => Some((y, a, true)),
        _ => None,
    }
}

fn binop_c(op: BinOp) -> &'static str {
    use BinOp::*;
    match op {
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Lt => "<",
        Le => "<=",
        Gt => ">",
        Ge => ">=",
        StrictEq | LooseEq => "==",
        StrictNe | LooseNe => "!=",
        _ => unreachable!(),
    }
}

/// `n, A_` after copying `args` into the argument area (a local array), or `0, NULL`
fn argv(fr: &emit_gc::Frame, args: &[LVal]) -> (String, String) {
    if args.is_empty() {
        (String::new(), "0, NULL".into())
    } else {
        (fr.arg_copies(args), format!("{}, {}", args.len(), fr.arg_array()))
    }
}

fn expr(f: &LFunc, fr: &emit_gc::Frame, strs: &Strings, op: &LOp) -> String {
    use BinOp::*;
    let v = |a: &LVal| fr.v(*a).to_string();
    match op {
        LOp::Opt(_) => unreachable!("emitted by lir_opt"),
        LOp::ConstF64(n) => c_double(*n),
        LOp::ConstBool(b) => b.to_string(),
        LOp::ConstUndef => "TSN2_UNDEF".into(),
        LOp::ConstNull => "TSN2_NULL".into(),
        LOp::ConstStr(i) => sname(&strs.list[*i as usize]),
        LOp::Param(i) => fr.param(*i),
        LOp::BoxF64(a) => format!("tsn2_numr({})", v(a)),
        LOp::BoxBool(a) => format!("tsn2_bool({})", v(a)),
        LOp::ToNumV(a) => format!("tsn2_tonum({})", v(a)),
        LOp::ToNumMixV(a) => format!("tsn2_tonum_mix({})", v(a)),
        LOp::BoolToF64(a) => format!("(double){}", v(a)),
        LOp::TruthyV(a) => format!("tsn2_truthy({})", v(a)),
        LOp::TruthyF64(a) => format!("({a} != 0 && {a} == {a})", a = v(a)),
        LOp::F64Bin(op, a, b) => {
            let (a, b) = (v(a), v(b));
            match op {
                Add | Sub | Mul | Div => format!("{a} {} {b}", binop_c(*op)),
                Mod => format!("tsn2p_fmod({a}, {b})"),
                Exp => format!("tsn2_pow({a}, {b})"),
                BitAnd => format!("(double)(tsn2_toi32({a}) & tsn2_toi32({b}))"),
                BitOr => format!("(double)(tsn2_toi32({a}) | tsn2_toi32({b}))"),
                BitXor => format!("(double)(tsn2_toi32({a}) ^ tsn2_toi32({b}))"),
                Shl => format!("(double)(int32_t)((uint32_t)tsn2_toi32({a}) << (tsn2_toi32({b}) & 31))"),
                Shr => format!("(double)(tsn2_toi32({a}) >> (tsn2_toi32({b}) & 31))"),
                UShr => format!("(double)((uint32_t)tsn2_toi32({a}) >> (tsn2_toi32({b}) & 31))"),
                _ => unreachable!(),
            }
        }
        LOp::F64Cmp(op, a, b) => format!("{} {} {}", v(a), binop_c(*op), v(b)),
        LOp::F64Neg(a) => format!("-{}", v(a)),
        LOp::F64BitNot(a) => format!("(double)(~tsn2_toi32({}))", v(a)),
        LOp::BoolNot(a) => format!("!{}", v(a)),
        LOp::BoolEq(eq, a, b) => format!("{} {} {}", v(a), if *eq { "==" } else { "!=" }, v(b)),
        // one operand a double boxed for this operation (a counter against an unknown bound): the double is tested no more
        LOp::VAdd(a, b) if let Some((x, y, swap)) = mixed(fr, *a, *b) => format!("tsn2_add_{}({}, {})", if swap { "vd" } else { "dv" }, if swap { v(&y) } else { v(&x) }, if swap { v(&x) } else { v(&y) }),
        LOp::VAdd(a, b) => format!("tsn2_add({}, {})", v(a), v(b)),
        LOp::VCmp(op @ (Lt | Gt | Le | Ge | StrictEq | StrictNe), a, b) if let Some((x, y, swap)) = mixed(fr, *a, *b) => {
            // x: the double, y: the value; `swap`: the double is the right operand
            let (x, y) = (v(&x), v(&y));
            // x < y / x <= y (x_left) or y < x / y <= x
            let cmp = |eq: bool, x_left: bool| -> String {
                let (n, l, r) = if x_left { ("dv", &x, &y) } else { ("vd", &y, &x) };
                format!("tsn2_{}_{n}({l}, {r})", if eq { "le" } else { "lt" })
            };
            match op {
                // a < b: the double on the left (x < y) or on the right (y < x)
                Lt => cmp(false, !swap),
                Le => cmp(true, !swap),
                // a > b is b < a
                Gt => cmp(false, swap),
                Ge => cmp(true, swap),
                StrictEq => format!("tsn2_seq_dv({x}, {y})"),
                _ => format!("!tsn2_seq_dv({x}, {y})"),
            }
        }
        LOp::VCmp(op, a, b) => {
            let (a, b) = (v(a), v(b));
            match op {
                Lt => format!("tsn2_lt({a}, {b})"),
                Gt => format!("tsn2_lt({b}, {a})"),
                Le => format!("tsn2_le({a}, {b})"),
                Ge => format!("tsn2_le({b}, {a})"),
                StrictEq => format!("tsn2_stricteq({a}, {b})"),
                StrictNe => format!("!tsn2_stricteq({a}, {b})"),
                LooseEq => format!("tsn2_looseeq({a}, {b})"),
                LooseNe => format!("!tsn2_looseeq({a}, {b})"),
                _ => unreachable!(),
            }
        }
        LOp::VToStr(a) => format!("tsn2_tostr({})", v(a)),
        LOp::VTypeof(a) => format!("tsn2_typeof({})", v(a)),
        LOp::VIsNullish(a) => format!("tsn2_nullish({})", v(a)),
        LOp::LoadMod(d) => gname(*d),
        // module variables are registered roots (not in the heap): no barrier
        LOp::StoreMod(d, x) => format!("{} = {}", gname(*d), v(x)),
        LOp::CallDirect(d, args) => format!("{}({})", fname(*d), ["NULL".to_string(), "TSN2_UNDEF".to_string(), "TSN2_UNDEF".to_string()].into_iter().chain(args.iter().map(v)).collect::<Vec<_>>().join(", ")),
        LOp::EvalMods(steps) => format!("tsn2_eval_mods(tsn2_mseq_{:016x}, {})", mseq_hash(steps), steps.len()),
        LOp::NewCell(x) => format!("tsn2_cell({})", v(x)),
        LOp::LoadCell(c) => format!("*{}", v(c)),
        LOp::StoreCell(c, x) => {
            if fr.needs_wb(*x) {
                format!("*{c} = {}, tsn2_wb({c})", v(x), c = v(c))
            } else {
                format!("*{} = {}", v(c), v(x))
            }
        }
        LOp::EnvCell(i) => fr.env(*i),
        LOp::EnvVal(i) => format!("env[{i}]"),
        LOp::MakeClosure(d, cells) => {
            let name = &nmname(*d);
            if cells.is_empty() {
                format!("tsn2_closure_u({}, {}, {name}, 0, NULL)", ename(*d), f_ctor(*d))
            } else {
                let (copies, vm) = fr.env_copies(f, cells);
                let mk = format!("tsn2_closure_u({}, {}, {name}, {}, {})", ename(*d), f_ctor(*d), cells.len(), fr.cell_array());
                let mk = if vm == 0 { mk } else { format!("tsn2_fn_vmask({mk}, {vm}u)") };
                format!("({copies}{mk})")
            }
        }
        LOp::FuncObj(d) => format!("tsn2_funcobj(&fo_{:016x}, {}, {}, {})", d.0, ename(*d), f_ctor(*d), nmname(*d)),
        LOp::This => fr.this(),
        LOp::NewTarget => fr.new_target(),
        LOp::Rt(name, args) => format!("{name}({})", args.iter().map(v).collect::<Vec<_>>().join(", ")),
        LOp::Construct(fv, args, nt, text) => {
            let (c, a) = argv(fr, args);
            format!("({c}tsn2_construct({}, {a}, {}, {}))", v(fv), v(nt), kname(&strs.list[*text as usize]))
        }
        LOp::VRel(op, a, b) => match op {
            InstanceOf => format!("tsn2_instanceof({}, {})", v(a), v(b)),
            In => format!("tsn2_has({}, {})", v(b), v(a)),
            _ => unreachable!(),
        },
        LOp::NewArr(vs) => match vs.as_slice() {
            [] => "tsn2_new_arr0()".to_string(),
            [x] => format!("tsn2_new_arr1({})", v(x)),
            [x, y] => format!("tsn2_new_arr2({}, {})", v(x), v(y)),
            _ => {
                let (c, a) = argv(fr, vs);
                format!("({c}tsn2_new_arr({a}))")
            }
        },
        LOp::CallMethodIC(n, ov, k, args) => {
            let (c, a) = argv(fr, args);
            format!("({c}tsn2_call_method({}, {}, &ic{}, {a}))", v(ov), kname(&strs.list[*k as usize]), site(f, *n))
        }
        LOp::CallMethodElem(ov, k, args) => {
            let (c, a) = argv(fr, args);
            format!("({c}tsn2_call_method_elem({}, {}, {a}))", v(ov), v(k))
        }
        LOp::Call(fv, t, args) => {
            let (c, a) = argv(fr, args);
            format!("({c}tsn2_call({}, {}, {a}))", v(fv), v(t))
        }
        LOp::NewObj(n, ks, vs) => {
            if ks.is_empty() {
                return format!("tsn2_new_obj0(&lit{})", site(f, *n));
            }
            let keys: Vec<String> = ks.iter().map(|k| kname(&strs.list[*k as usize])).collect();
            let (c, _) = argv(fr, vs);
            format!("({c}tsn2_new_obj(&lit{}, {}, (TsnStr2 *[]){{{}}}, {}))", site(f, *n), ks.len(), keys.join(", "), fr.arg_array())
        }
        LOp::GlobalIC(n, k) => format!("tsn2_global_get({}, &ic{})", kname(&strs.list[*k as usize]), site(f, *n)),
        LOp::RegExpLit(n, b, fl, false) => format!("tsn2_regexp_lit(&rl{}, {}, {})", site(f, *n), kname(&strs.list[*b as usize]), c_str(&strs.list[*fl as usize])),
        LOp::RegExpLit(n, b, fl, true) => format!("tsn2_regexp_lit1(&rl{}, {}, {})", site(f, *n), kname(&strs.list[*b as usize]), c_str(&strs.list[*fl as usize])),
        // (tsn2p_getlen2, tsn2p_get_elema2 / v2 below: a string's and an array's inline where a loop runs the block, else their
        // `_o` twins, the forms before them: emit_c_cold.rs, rt/tsn2_elem.h)
        LOp::GetIC(n, o, k) if strs.list[*k as usize] == "length" => format!("tsn2{}({}, {}, &ic{})", if dual() && dualk() != 2 { "p_getlen2" } else { "_getlen" }, v(o), kname(&strs.list[*k as usize]), site(f, *n)),
        LOp::GetIC(n, o, k) => format!("tsn2_get({}, {}, &ic{})", v(o), kname(&strs.list[*k as usize]), site(f, *n)),
        // the card barrier is emitted only for values that may be heap pointers
        // (a boxed double: tsn2_setn, whose inline cache may hold a slot of kind number, rt/tsn2_kind.h)
        LOp::SetIC(n, o, k, x) => format!("tsn2_set{}({}, {}, {}, &ic{})", if fr.needs_wb(*x) { "_wb" } else if fr.boxed[*x as usize] { "n" } else { "" }, v(o), kname(&strs.list[*k as usize]), v(x), site(f, *n)),
        // (a number key: inline on typed arrays)
        // (a key of any value with opt ckeys: the closed-world check, rt/tsn2_closed.h)
        LOp::GetElemV(o, k) if !fr.boxed[*k as usize] && ckeys() => format!("tsn2_get_elem_cw({}, {})", v(o), v(k)),
        // o[K], K a module variable (yaml's `node[NODE_TYPE]`, NODE_TYPE = Symbol.for(..)): a symbol key reads through a site cache
        LOp::GetElemV(o, k) if fr.modkey[*k as usize] => format!("{}({}, {}, &{})", get_elem_s(), v(o), v(k), modkey_pic(f, *k)),
        LOp::GetElemV(o, k) => format!("tsn2p_get_elem{}{}({}, {})", if fr.boxed[*k as usize] { "a" } else { "v" }, if dual() && dualk() != 1 { "2" } else { "" }, v(o), v(k)),
        LOp::SetElemV(o, k, x) => format!("if (!tsn2p_set_elem{4}({0}, {1}, {2})) tsn2_set_elem{3}({0}, {1}, {2})", v(o), v(k), v(x), if fr.needs_wb(*x) { "_wb" } else { "" }, if fr.boxed[*k as usize] { "a" } else { "v" }),
        LOp::Native(name, args) if name.starts_with(crate::inline::FNIS) && args.len() == 1 => {
            format!("tsn2_bool(tsn2p_isfnc({}, e_{}))", v(&args[0]), &name[crate::inline::FNIS.len()..])
        }
        // (inline.rs Guard::MapUnused: the method is the lib's map and the receiver a plain array for ArraySpeciesCreate)
        LOp::Native(name, args) if name.starts_with(crate::inline::FNIS) && args.len() == 2 => {
            format!("tsn2_bool(tsn2p_isfnc({}, e_{}) && tsn2_arr_species_plain_c({}))", v(&args[0]), &name[crate::inline::FNIS.len()..], v(&args[1]))
        }
        // (mir_yieldstar.rs: sync yield* inline guard: %GeneratorPrototype% intact, and optionally method == e_<id>)
        LOp::Native(name, args) if name.starts_with(crate::mir_yieldstar::GENIS) && args.is_empty() => "tsn2_bool(tsn2_gen_proto_plain())".to_string(),
        LOp::Native(name, args) if name.starts_with(crate::mir_yieldstar::GENIS) && args.len() == 1 => {
            format!("tsn2_bool(tsn2p_isfnc({}, e_{}) && tsn2_gen_proto_plain())", v(&args[0]), &name[crate::mir_yieldstar::GENIS.len()..])
        }
        // (rt/tsn2_bytes.h tsn2p_dv_get: DataView's integer reads inline; TSN_V2_DVINL=0 off)
        LOp::Native(name, args) if name == "__tsn2_dv_get" && args.len() == 4 && dv_inline() => format!("tsn2p_dv_get({})", args.iter().map(|&a| v(&a).to_string()).collect::<Vec<_>>().join(", ")),
        LOp::Native(name, args) => format!("{name}({})", args.iter().map(|&a| v(&a).to_string()).collect::<Vec<_>>().join(", ")),
        LOp::ConsoleLog(args) => {
            let (c, a) = argv(fr, args);
            format!("({c}tsn2_console_log({a}))")
        }
        _ => unreachable!("emitted by emit_c_exc.rs: {op:?}"),
    }
}

fn c_double(n: f64) -> String {
    if n.is_nan() {
        "NAN".into()
    } else if n.is_infinite() {
        if n > 0.0 { "INFINITY".into() } else { "(-INFINITY)".into() }
    } else {
        format!("{n:?}")
    }
}

/// The runtime string of a constant (docs/design-v2-ir.md §8.2): UTF-16 code units, stored one byte per unit when every
/// unit is <= 0xFF (Latin-1), else two bytes per unit.
fn intern_expr(s: &str) -> String {
    let units = utf16_units(s);
    if units.iter().all(|&u| u <= 0xFF) {
        let mut o = String::from("\"");
        for &u in &units {
            match u {
                0x22 => o.push_str("\\\""),
                0x5c => o.push_str("\\\\"),
                0x0a => o.push_str("\\n"),
                0x20..=0x7e => o.push(u as u8 as char),
                _ => {
                    let _ = write!(o, "\\{:03o}", u);
                }
            }
        }
        o.push('"');
        return format!("tsn2_intern({o}, {})", units.len());
    }
    let list = units.iter().map(|u| format!("0x{u:x}")).collect::<Vec<_>>().join(",");
    format!("tsn2_intern16((const uint16_t[]){{{list}}}, {})", units.len())
}

/// UTF-16 code units of a cooked JavaScript string constant.
pub fn utf16_units(s: &str) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
    out.extend(crate::js_string::units(s));
    out
}

fn c_str(s: &str) -> String {
    quote_bytes(s.as_bytes())
}

// Runtime function names are read as WTF-8, including inferred property names.
fn c_js_str(s: &str) -> String {
    quote_bytes(&tsrs_core::stringutil::js_string_as_wtf8(s))
}

fn quote_bytes(bytes: &[u8]) -> String {
    let mut o = String::from("\"");
    for &b in bytes {
        match b {
            b'"' => o.push_str("\\\""),
            b'\\' => o.push_str("\\\\"),
            b'\n' => o.push_str("\\n"),
            0x20..=0x7e => o.push(b as char),
            _ => {
                let _ = write!(o, "\\{:03o}", b);
            }
        }
    }
    o.push('"');
    o
}

/// `dual=off` (TSN_V2_OPT, or TSN_V2_DUAL=off): no inline string path at `o[i]` / `o.length` sites of unknown receivers (the
/// A of docs/REPORT-v2num.md's table)
fn dual() -> bool {
    crate::predict::pspec::dual() != 0
}
fn dualk() -> u8 {
    crate::predict::pspec::dualk()
}

/// TSN_V2_DVINL=0: DataView's integer reads through the call __tsn2_dv_get (A/B of tsn2p_dv_get). On: noble-hashes 0.965,
/// pi's .text +1.8 KB (the DataView / Buffer read bodies a loop calls directly)
fn dv_inline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSN_V2_DVINL").map_or(true, |v| v != "0"))
}

/// TSN_V2_ARR4=0: disable pre-allocating cap=4 for local `[]` that gets pushed to (A/B of tsn2_new_arr4; REPORT-v2v1 2.9).
fn arr4_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TSN_V2_ARR4").map_or(true, |v| v != "0"))
}

/// True when a local empty array `dst` (`[]`) defined in `def_bi` is pushed to in a non-throwing block of `f`, AND either:
///  - every normal return path from `def_bi` passes through a push block (same block or post-dominates `def_bi`), or
///  - a push block lies on a loop cycle not containing `def_bi` (a builder loop after `dst = []`, avoiding `if (rare) a.push()`
///    which otherwise wastes capacity on every unpushed call like yaml's `stringifyProps`: +15.9 MiB alloc / +10.5 MiB peak).
fn is_pushed_empty_arr(f: &LFunc, strs: &Strings, dst: LVal) -> bool {
    if !arr4_on() {
        return false;
    }
    let Some(def_bi) = f.blocks.iter().position(|b| b.insts.iter().any(|i| i.dst == dst)) else {
        return false;
    };
    let mut push_blocks = vec![false; f.blocks.len()];
    let mut any_push = false;
    for (bi, b) in f.blocks.iter().enumerate() {
        if matches!(b.term, LTerm::Throw(..) | LTerm::Unreachable) {
            continue;
        }
        if b.insts.iter().any(|i| match &i.op {
            LOp::Opt(super::lir_opt::OOp::ArrPush(o, _)) => *o == dst,
            LOp::CallMethodIC(_, o, k, _) => *o == dst && strs.list[*k as usize] == "push",
            LOp::Opt(super::lir_opt::OOp::CallM(_, o, k, _)) => *o == dst && strs.list[*k as usize] == "push",
            _ => false,
        }) {
            push_blocks[bi] = true;
            any_push = true;
        }
    }
    if !any_push {
        return false;
    }
    if push_blocks[def_bi] {
        return true;
    }
    // 1. Does a push block lie on a loop cycle that does not pass through def_bi?
    let mut vis = vec![false; f.blocks.len()];
    let mut stack = Vec::new();
    for (pbi, &is_p) in push_blocks.iter().enumerate() {
        if !is_p {
            continue;
        }
        vis.fill(false);
        stack.clear();
        for (s, _) in exc::succs(&f.blocks[pbi]) {
            let s = s as usize;
            if s == pbi {
                return true;
            }
            if s != def_bi && !vis[s] {
                vis[s] = true;
                stack.push(s);
            }
        }
        while let Some(u) = stack.pop() {
            for (s, _) in exc::succs(&f.blocks[u]) {
                let s = s as usize;
                if s == pbi {
                    return true;
                }
                if s != def_bi && !vis[s] {
                    vis[s] = true;
                    stack.push(s);
                }
            }
        }
    }
    // 2. Otherwise, require that no normal Return is reachable from def_bi without passing through a push block.
    vis.fill(false);
    stack.clear();
    vis[def_bi] = true;
    stack.push(def_bi);
    while let Some(u) = stack.pop() {
        if matches!(f.blocks[u].term, LTerm::Return(..)) {
            return false;
        }
        for (s, _) in exc::succs(&f.blocks[u]) {
            let s = s as usize;
            if !push_blocks[s] && !vis[s] {
                vis[s] = true;
                stack.push(s);
            }
        }
    }
    true
}

#[cfg(test)]
mod recursive_base_tests {
    use super::*;
    use crate::lir_opt::OOp;

    fn arm(ops: Vec<LOp>) -> LBlock {
        let result = ops.len() as u32;
        let insts = ops.into_iter().enumerate()
            .map(|(i, op)| LInst { dst: i as u32 + 1, op, exc: LExc::None, src: u32::MAX })
            .collect();
        LBlock { params: vec![], term: LTerm::Return(result), insts }
    }

    #[test]
    fn only_hints_the_integer_specialization() {
        let id = DeclId(7);
        let call = || LOp::CallDirect(id, vec![0]);
        let leaf = arm(vec![LOp::ConstF64(0.0)]);
        let branch = arm(vec![call(), call()]);
        let hint = |ptys: &[LTy], rty| recursive_base(id, ptys, rty, &leaf, &branch);
        assert_eq!(hint(&[LTy::I32], LTy::F64), Some(true));
        assert_eq!(hint(&[LTy::F64], LTy::F64), None);
        assert_eq!(hint(&[LTy::I32, LTy::I32], LTy::F64), None);
        assert_eq!(hint(&[LTy::I32], LTy::V), None);
    }

    #[test]
    fn direct_recursive_calls_on_either_side() {
        let id = DeclId(7);
        let call = || LOp::Opt(OOp::Call { d: id, env: None, this: None, args: vec![0] });
        let leaf = arm(vec![LOp::Opt(OOp::Conv(LTy::I32, LTy::F64, 0))]);
        let branch = arm(vec![call(), call(), LOp::F64Bin(BinOp::Add, 1, 2)]);
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &leaf, &branch), Some(true));
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &branch, &leaf), Some(false));
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &arm(vec![]), &branch), Some(true));
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &branch, &branch), None);
    }

    #[test]
    fn skips_single_calls_other_callees_and_local_handlers() {
        let id = DeclId(7);
        let call = |d| LOp::CallDirect(d, vec![0]);
        let leaf = arm(vec![LOp::ConstF64(0.0)]);
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &leaf, &arm(vec![call(id)])), None);
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &leaf, &arm(vec![call(id), call(DeclId(8))])), None);
        let mut branch = arm(vec![call(id), call(id)]);
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &leaf, &branch), Some(true));
        branch.insts[0].exc = LExc::To(3, vec![]);
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &leaf, &branch), None);
        branch.insts[0].exc = LExc::None;
        branch.term = LTerm::Jump(3, vec![]);
        assert_eq!(recursive_base(id, &[LTy::I32], LTy::F64, &leaf, &branch), None);
    }
}
