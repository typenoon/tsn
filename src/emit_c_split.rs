//! Split emission (TSN_V2_SPLIT=<dir>, docs/design-v2-ir.md §9.3): the program as many C translation units instead of
//! one file, so the C compiler runs in parallel and an edit recompiles only the units whose text changed.
//!
//! - One unit per source module (`<file stem>_<path hash>.c`); a module whose C is over SPLIT_BYTES goes into 2^n parts
//!   by a hash of each function's id (`…_<part>.c`). File names depend on paths (and that size step) only, never on order.
//! - No shared program header: a unit declares exactly what its text names. Function entries (`f_`/`e_`/`c_`) have
//!   external linkage; a function's object cache `fo_`, name `nm_` and [[Construct]] entry `ct_` are defined by the
//!   unit holding the function, a module variable `g_` by a unit of its module; the others declare them `extern`.
//!   `ln_`/`cap_` are enum constants, repeated where named.
//! - Content-addressed constants are weak definitions in every unit that names them (the linker keeps one), with no
//!   startup code (emit_c_consts.rs): strings `ks_` are static interned string objects (`k_` / `s_` macros), BigInts and
//!   literal shapes' hidden classes `hcl_` are made on first use; `lt_` line texts stay `static`. So adding a string or a
//!   shape to a function changes that function's unit, and main.c (the static intern table over every string constant).
//! - `main.c`: `main` (the module inits) and the static intern table. Module variables and function-object caches are
//!   GC roots by data (sections tsn2_roots / tsn2_oroots). The runtime is one more unit (rt/tsn2_rt.c,
//!   -DTSN2_RT_IMPL), compiled once.
//! - A generated `Makefile` compiles changed units in parallel (`make -j`) and links `prog`; files are written only when
//!   their text changed, so make's timestamps see only real changes.
use super::{c_js_str, cmt, cty, ename, fname, gname, nmname, sname, Unit};
use super::super::hir::DeclId;
use super::super::lir::LTy;
use super::super::predict::Shape;
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// a module's C above this size is split into parts (by function), so no unit is much bigger than this
const SPLIT_BYTES: usize = 4 << 20;

/// one C file of a split program
pub struct File {
    pub name: String,
    pub text: String,
}

fn mix(x: u64) -> u64 {
    let x = x.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^ (x >> 29)
}

/// the unit name of module `path`: its file stem (C-identifier characters) and a hash of the whole path
fn module_name(path: &str) -> String {
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.split('.').next().unwrap_or(stem);
    let stem: String = stem.chars().take(24).map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(path).as_bytes());
    format!("{stem}_{}", &h.hex()[..8])
}

/// symbol kinds a unit's text can name across units
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Ref {
    Fn,
    Var,
}

/// The function / module-variable ids a C text names (`f_`, `e_`, `c_`, `fo_`, `nm_`, `ct_`, `cap_`, `ln_`, `g_` +
/// 16 hex digits, as a whole identifier).
fn scan_refs(t: &str, out: &mut BTreeSet<(Ref, u64)>) {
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
        let kind = match &t[s..u] {
            "f" | "e" | "c" | "fo" | "nm" | "ct" | "cap" | "ln" => Ref::Fn,
            "g" => Ref::Var,
            _ => continue,
        };
        if let Ok(v) = u64::from_str_radix(&t[u + 1..u + 17], 16) {
            out.insert((kind, v));
        }
        i = u + 17;
    }
}

/// Module init functions (and the static modules' startup functions) run once: sections of their own keep them off the
/// pages of the code that runs again (an explicit section also turns gcc's hot/cold partitioning off for them alone).
/// The linker's default script puts `.text.hot.*` together (other `.text.<name>` sections stay with their file's code);
/// order.ld (emit_c_layout.rs) also puts the inits, `.text.hot.tsn2_init.<id>`, in the order they run.
pub(super) const INIT_SEC: &str = "__attribute__((TSN2_INIT_ATTR(section(\".text.hot.tsn2_init\")))) ";

fn proto(o: &mut String, u: &Unit, inits: &[DeclId]) {
    let sec = if inits.contains(&u.id) {
        format!("__attribute__((TSN2_INIT_ATTR(section(\".text.hot.tsn2_init.{:016x}\")))) ", u.id.0)
    } else {
        super::super::heat::c_attr(u.id).to_string()
    };
    let ps = ["TsnV *env".to_string(), "TsnV this_".to_string(), "TsnV nt_".to_string()].into_iter().chain(u.ptys.iter().enumerate().map(|(i, t)| format!("{} a{i}", cty(*t)))).collect::<Vec<_>>().join(", ");
    let _ = writeln!(o, "{sec}{} {}({ps}); // {}", cty(u.rty), fname(u.id), cmt(&u.name));
}

const HEAD: &str = "// generated by tsn v2 (split emission, src/emit_c_split.rs)\n#ifndef TSN2_MULTI\n#define TSN2_MULTI 1\n#endif\n#include \"tsn2.h\"\n#include \"tsn2_node.h\"\n#define TSN2_UFN\n#define TSN2_ONCE __attribute__((cold))\n#define TSN2_WEAK __attribute__((weak))\n#ifdef __ELF__\n#define TSN2_KS(n) __attribute__((weak, section(\".gnu.linkonce.r.\" #n)))\n#else\n#define TSN2_KS(n) __attribute__((weak))\n#endif\n#if defined(__ELF__) && !defined(__PIE__)\n#define TSN2_KP(n) __attribute__((weak, section(\".gnu.linkonce.r.\" #n)))\n#else\n#define TSN2_KP(n) __attribute__((weak))\n#endif\nstatic __attribute__((cold, noinline, unused)) void tsn2_ago_miss(void) { __asm__ volatile(\"\"); }\n\n";

/// The program as C files (`main.c` last). `owner`: the module (index into `paths`) of each function and module variable.
pub fn link_split(units: &[Unit], module_vars: &[DeclId], inits: &[DeclId], esm: bool, owner: &FxHashMap<DeclId, usize>, paths: &[String], src: &super::fnsrc::Table, img: &super::super::modeval::Image) -> Vec<File> {
    let byid: FxHashMap<u64, &Unit> = units.iter().map(|u| (u.id.0, u)).collect();
    let typed: BTreeMap<DeclId, LTy> = units.iter().flat_map(|u| u.mods.iter().copied()).collect();
    // modules → their units' parts
    let mut size: BTreeMap<usize, usize> = BTreeMap::new();
    for u in units {
        *size.entry(owner.get(&u.id).copied().unwrap_or(usize::MAX)).or_default() += u.text.len();
    }
    let parts = |m: usize| size.get(&m).map_or(1, |s| s.div_ceil(SPLIT_BYTES).next_power_of_two());
    let file_of = |m: usize, id: u64| {
        let base = if m == usize::MAX { "other".to_string() } else { module_name(&paths[m]) };
        let n = parts(m);
        if n > 1 { format!("{base}_{}", mix(id) & (n as u64 - 1)) } else { base }
    };
    #[derive(Default)]
    struct Tu<'a> {
        units: Vec<&'a Unit>,
        vars: Vec<DeclId>,
        statics: Vec<DeclId>,
    }
    let mut tus: BTreeMap<String, Tu> = BTreeMap::new();
    for u in units {
        tus.entry(file_of(owner.get(&u.id).copied().unwrap_or(usize::MAX), u.id.0)).or_default().units.push(u);
    }
    for d in module_vars {
        tus.entry(file_of(owner.get(d).copied().unwrap_or(usize::MAX), d.0)).or_default().vars.push(*d);
    }
    // static modules' startup functions (emit_c_static.rs): in the unit their init function would have been in
    for i in super::statics::with_startup(img) {
        tus.entry(file_of(owner.get(&i).copied().unwrap_or(usize::MAX), i.0)).or_default().statics.push(i);
    }
    for tu in tus.values_mut() {
        tu.units.sort_by_key(|u| u.id);
        tu.vars.sort();
    }
    let all: Vec<&Unit> = { let mut v: Vec<&Unit> = units.iter().collect(); v.sort_by_key(|u| u.id); v };
    let plan = src.plan(&all);
    // precompute static startup code and global sets of referenced [[Call]] entries (`used_e`) and function-object caches (`used_fo`)
    let sts: Vec<String> = tus.values().map(|tu| tu.statics.iter().map(|i| super::statics::module_fn(img, *i)).collect()).collect();
    let (mut used_e, mut used_fo) = (rustc_hash::FxHashSet::default(), rustc_hash::FxHashSet::default());
    for u in units {
        super::scan_entry_refs(&u.text, &mut used_e, &mut used_fo);
    }
    for st in &sts {
        super::scan_entry_refs(st, &mut used_e, &mut used_fo);
    }
    let mut files = Vec::new();
    let mut all_consts: Vec<(String, &str)> = Vec::new();
    let mut ti_units: Vec<String> = Vec::new();
    for ((name, tu), st) in tus.iter().zip(sts.iter()) {
        let own: BTreeSet<u64> = tu.units.iter().map(|u| u.id.0).collect();
        let own_vars: BTreeSet<u64> = tu.vars.iter().map(|d| d.0).collect();
        let mut refs = BTreeSet::new();
        for u in &tu.units {
            scan_refs(&u.text, &mut refs);
            refs.insert((Ref::Fn, u.id.0));
        }
        for d in &tu.vars {
            refs.insert((Ref::Var, d.0));
        }
        // static modules' startup functions (emit_c_static.rs) name module variables and function objects of other units
        scan_refs(st, &mut refs);
        let mut o = format!("{HEAD}{}", super::fast::PRAGMA);
        super::dispatch::header(&mut o);
        // constants: weak definitions with no startup code (emit_c_consts.rs)
        let mut shapes: Vec<&Shape> = tu.units.iter().flat_map(|u| u.shapes.iter()).collect();
        shapes.sort_by_key(|s| s.cname());
        shapes.dedup_by_key(|s| s.cname());
        let mut consts: Vec<(String, &str)> = tu.units.iter().flat_map(|u| u.strings.iter()).map(|s| (sname(s), s.as_str())).chain(shapes.iter().flat_map(|s| s.keys.iter()).map(|k| (sname(k), k.as_str()))).collect();
        consts.sort();
        consts.dedup_by(|a, b| a.0 == b.0);
        super::consts::defs(&mut o, &consts, true);
        super::consts::shapes(&mut o, &shapes, "TSN2_WEAK ");
        all_consts.extend(consts.iter().map(|(n, t)| (n.clone(), *t)));
        o.extend(tu.statics.iter().map(|i| super::statics::obj_decls(img, *i)));
        for &(k, v) in &refs {
            match k {
                Ref::Var => {
                    let d = DeclId(v);
                    let tagged = !typed.contains_key(&d);
                    let t = typed.get(&d).copied().unwrap_or(LTy::V);
                    if own_vars.contains(&v) {
                        let mut tail = super::statics::init_tail(img, d, t);
                        if tail.is_empty() && tagged {
                            tail = " = TSN2_UNDEF".to_string();
                        }
                        let _ = writeln!(o, "{} {}{tail};", cty(t), gname(d));
                        if tagged {
                            super::consts::root(&mut o, &gname(d));
                        }
                    } else {
                        let _ = writeln!(o, "extern {} {};", cty(t), gname(d));
                    }
                }
                Ref::Fn => {
                    let Some(u) = byid.get(&v) else { continue };
                    proto(&mut o, u, inits);
                    if used_e.contains(&v) {
                        let _ = writeln!(o, "TsnV {}(TsnFn2 *self, TsnV this_, int argc, const TsnV *argv);", ename(u.id));
                        if let Some(p) = u.ctor_proto() {
                            let _ = writeln!(o, "{p}");
                        }
                        let _ = writeln!(o, "enum {{ ln_{v:016x} = {}, cap_{v:016x} = {} }};", u.length, if u.construct { u.inst_hint } else { 0 });
                        if own.contains(&v) {
                            let ct = u.ctor();
                            let _ = writeln!(o, "const char {}[] = {}; const TsnCtor2 ct_{v:016x} = {ct};", nmname(u.id), c_js_str(&u.name));
                        } else {
                            let _ = writeln!(o, "extern const char {}[]; extern const TsnCtor2 ct_{v:016x};", nmname(u.id));
                        }
                    }
                    if used_fo.contains(&v) {
                        if own.contains(&v) {
                            let _ = writeln!(o, "TsnFn2 *fo_{v:016x};");
                            super::consts::oroot(&mut o, &format!("fo_{v:016x}"));
                        } else {
                            let _ = writeln!(o, "extern TsnFn2 *fo_{v:016x};");
                        }
                    }
                }
            }
        }
        let mut mseqs: BTreeSet<u64> = BTreeSet::new();
        for u in &tu.units {
            for (h, _) in &u.mod_seqs {
                mseqs.insert(*h);
            }
        }
        for h in mseqs {
            let _ = writeln!(o, "extern const uint8_t tsn2_mseq_{h:016x}[];");
        }
        o.push('\n');
        for u in &tu.units {
            o.push_str(&u.text);
            if used_e.contains(&u.id.0) {
                o.push_str(&u.entry_text);
            }
        }
        src.emit_entries(&mut o, &tu.units, &plan, true, &used_e);
        o.push_str(st);
        // static modules' startup functions (emit_c_static.rs): the one startup code a unit still has, called by main
        if !tu.statics.is_empty() {
            let _ = writeln!(o, "{INIT_SEC}void ti_{name}(void) {{");
            o.extend(tu.statics.iter().map(|i| super::statics::call(*i)));
            o.push_str("}\n");
            ti_units.push(name.clone());
        }
        files.push(File { name: format!("{name}.c"), text: o });
    }
    // main.c
    let mut o = format!("{HEAD}{}", super::fast::PRAGMA);
    super::dispatch::header(&mut o);
    super::dispatch::entries(&mut o, &all, &used_e);
    all_consts.sort();
    all_consts.dedup_by(|a, b| a.0 == b.0);
    super::consts::intern_table(&mut o, &all_consts, true);
    let mut rx = HEAD.to_string();
    super::super::regex_c::table(&mut rx, &all_consts, true);
    files.push(File { name: "tsn2_regex.c".into(), text: rx });
    let mut sz = HEAD.to_string();
    plan.emit_chunks(&mut sz, "");
    files.push(File { name: "tsn2_srcz.c".into(), text: sz });
    let mut fnstr = super::srcpos::StrPool::new();
    super::emit_fnsyms(&mut o, &all, &mut fnstr);
    src.index(&mut o, &all, &plan, &mut fnstr, true);
    fnstr.emit(&mut o);
    for name in &ti_units {
        let _ = writeln!(o, "void ti_{name}(void);");
    }
    let mut declared_fns: rustc_hash::FxHashSet<DeclId> = Default::default();
    for i in inits {
        if let Some(u) = byid.get(&i.0) {
            proto(&mut o, u, inits);
            declared_fns.insert(*i);
        }
    }
    super::emit_mod_tables(&mut o, &all, true, &declared_fns);
    o.push_str("__attribute__((hot)) int main(int argc, char **argv) {\n  tsn2_gc_stack_base(__builtin_frame_address(0));\n");
    // (every built-in group: the units are other files)
    o.push_str(&super::group_inits(&[]));   // (every group: no text)
    o.push_str("  tsn2_start(argc, argv);\n");
    o.push_str(&crate::pins::main_c());
    if esm {
        o.push_str("  tsn2_esm = true;\n");
    }
    for name in &ti_units {
        let _ = writeln!(o, "  ti_{name}();");
    }
    super::run_inits(&mut o, inits, false);
    files.push(File { name: "main.c".into(), text: o });
    files
}

/// The Makefile of a split program: `make -C <dir> -j RT=<rt> [CC=…] [CFLAGS=…]` builds `prog`.
/// `defs`: the runtime configuration (TSN2_EK …) every unit, the runtime's included, is compiled with (also written to
/// `rt.defs`, which rt.o depends on: a change of them rebuilds the runtime). The program's units
/// get line tables (STACKFLAGS, -g1: Error.stack positions, rt/tsn2_stack.h); the runtime's needs none.
/// The line tables do not stay in the executable: DEBUGSPLIT moves the debug sections to `prog.debug` (found through
/// .gnu_debuglink next to the executable; `make DEBUGSPLIT=:` keeps them in). Copy both files together.
/// The program is linked as a position-dependent executable (no load-time relocations of its pointer tables: REPORT-v2pi
/// §21) unless TSN_V2_PIE=1 at build time; `make PIE= PIELD=` also restores the toolchain's default.
/// FRAMES: how Error.stack finds the frames. On x86-64 Linux by a table made from the frame information after the link
/// (rt/tsn2_unwind.h: no .eh_frame of the program's in the executable); `make FRAMES=`: by .eh_frame and the unwinder;
/// `make FRAMES="-fno-omit-frame-pointer -fno-asynchronous-unwind-tables -DTSN2_FP"`: by frame pointers (REPORT-v2pi §34, §35).
/// ALIGN: gcc aligns jump targets at 16 bytes; most here are a check's exit, 10 bytes of code. Loops and functions stay aligned.
/// ORDERLD: the code in the order of order.ld (emit_c_layout.rs) when the linker can (GNU ld 2.43+); `make ORDERLD=` not.
/// LAZYOPT: the flags of the units of modules only an import() runs (set_lazy_modules; default -Os; `make LAZYOPT=`: as the others).
/// PACK: the sections read only after an error (PACK_SECTIONS) stay compressed in the file (rt/tsn2_pack.h; REPORT-v2size §5):
/// two links and the build tool tsn2_pack.c, position-dependent programs only; `make PACK=` or TSN_V2_PACK=0 at build time: one link as before.
/// Runtime PGO (docs/ago-v2.md "Runtime PGO"): `make RTGEN=1` builds the runtime unit instrumented (every run of `prog` adds to
/// rt.gcda in the build directory), `make RTPROF=<file.gcda>` builds it with that profile (-fprofile-use; partial training: a
/// function the training never entered is compiled as without a profile; `RTPART=`: for size instead). In both the unit is compiled as `v2/tsn2_rt.c`
/// through a link (the name the shipped profile's static functions were trained under, rt/prof/README.md).
/// The sections PACK keeps compressed in the file until a reader needs them (rt/tsn2_pack.h; REPORT-v2size §5): read only
/// when a stack is symbolized, an error reported, or a function's source asked for; no load-time relocations (position-dependent).
pub const PACK_SECTIONS: &str = "tsn2_ptab tsn2_fns tsn2_fnstr tsn2_src";

/// The linker scripts of PACK: the packed sections after .bss, data in the first link (pack1.ld), zero-filled memory in the
/// second (pack2.ld); both place them the same way, so every address is the same (tsn2_pack.c checks it).
pub fn pack_ld(noload: bool) -> String {
    let mut o = String::from("/* generated by tsn v2 (src/emit_c_split.rs): rt/tsn2_pack.h */\nSECTIONS\n{\n");
    for s in PACK_SECTIONS.split(' ') {
        let _ = writeln!(o, "  {s}{} : ALIGN(8) {{ PROVIDE(__start_{s} = .); KEEP(*({s})) PROVIDE(__stop_{s} = .); }}", if noload { " (NOLOAD)" } else { "" });
    }
    o.push_str("}\nINSERT AFTER .bss;\n");
    o
}

/// The modules only an `import()` (or a require() of an ES module) runs: none of them is in the program's module order, so
/// nothing of them runs unless that code path does (provider SDKs loaded for one kind of agent: REPORT-v2size §6). Their
/// units are compiled for size (LAZYOPT, -Os). Set once per build (compile.rs). Opt-in, TSN_V2_LAZYOS=1, until a large Node.js
/// daemon's times with it are measured (most of its code is behind an import()).
static LAZY: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn set_lazy_modules(paths: Vec<String>) {
    let on = std::env::var("TSN_V2_LAZYOS").is_ok_and(|v| v == "1");
    *LAZY.lock().unwrap() = if on { paths } else { Vec::new() };
}
/// the units of the lazy modules (a module's unit is `<module_name>` or, split in parts, `<module_name>_<n>`)
fn lazy_units(files: &[File]) -> Vec<String> {
    let bases: rustc_hash::FxHashSet<String> = LAZY.lock().unwrap().iter().map(|p| module_name(p)).collect();
    if bases.is_empty() {
        return Vec::new();
    }
    files
        .iter()
        .map(|f| f.name.trim_end_matches(".c"))
        .filter(|n| bases.contains(*n) || n.rsplit_once('_').is_some_and(|(b, k)| k.bytes().all(|c| c.is_ascii_digit()) && bases.contains(b)))
        .map(|n| format!("{n}.o"))
        .collect()
}

// Shared by the ELF and Mach-O Makefiles. Append after 'prog' so the additional
// target never becomes the default. Keep the profile stamp after returning to a
// plain build: all objects must be newer than the last mode transition, including
// when the preceding make was interrupted after rebuilding only some objects.
const LLVM_PGO: &str = r#"
# Clang IR PGO for all split units and the runtime. See docs/guide/cli.md.
# For a separate host link, use @objects.rsp from this directory and link
# with -fprofile-generate during training (Clang adds compiler-rt).
.PHONY: objects
objects: $(OBJS) rt.o
	@printf '%s\n' $(OBJS) rt.o > objects.rsp

SPLITFLAGS = -w
ifneq ($(LLVMGEN)$(LLVMPROF),)
ifneq ($(RTGEN)$(RTPROF),)
$(error Do not mix LLVMGEN/LLVMPROF with runtime-only RTGEN/RTPROF)
endif
ifneq ($(LLVMGEN),)
ifneq ($(LLVMGEN),1)
$(error Set LLVMGEN=1 to instrument for Clang IR PGO)
endif
ifneq ($(LLVMPROF),)
$(error Set only one of LLVMGEN or LLVMPROF)
endif
SPLITFLAGS = -w -ffp-contract=off -fprofile-generate
override LDFLAGS += -fprofile-generate
else
# Do not hide mismatches between the training and optimized builds under -w.
SPLITFLAGS = -Wno-everything -Werror=profile-instr-out-of-date -Werror=profile-instr-unprofiled -ffp-contract=off -fprofile-use="$(LLVMPROF)"
endif
endif

# Recheck once per invocation. Compare content so a copied, older profile or
# one replaced in place invalidates every object, with no rebuild on a match.
ifneq ($(LLVMGEN)$(LLVMPROF)$(wildcard .tsn-llvm-pgo),)
export TSN_PGO_KEY := $(CC)|$(RT)|$(CFLAGS)|$(SPLITFLAGS)|$(DEFS)|$(PIE)|$(FRAMES)|$(LAZYOPT)|$(LDFLAGS)
.PHONY: check-llvm-pgo
$(OBJS) rt.o: .tsn-llvm-pgo
.tsn-llvm-pgo: check-llvm-pgo
ifneq ($(LLVMGEN)$(LLVMPROF),)
	@$(CC) --version | grep -iq clang || { echo "LLVM PGO requires CC=clang or a Clang cross compiler" >&2; exit 1; }
endif
	@printf '%s\n' "$$TSN_PGO_KEY" > $@.tmp
ifneq ($(LLVMPROF),)
	@cksum < "$(LLVMPROF)" >> $@.tmp
endif
	@if cmp -s $@.tmp $@; then rm -f $@.tmp; else mv -f $@.tmp $@; fi
endif
"#;

// The generated Makefile changes when a module disappears. Make prog depend
// on it too, since every remaining object can be older than the executable.
pub fn makefile(files: &[File], defs: &str) -> String {
    let objs: Vec<String> = files.iter().map(|f| f.name.replace(".c", ".o")).collect();
    let lazy = lazy_units(files);
    let lazy_rule = if lazy.is_empty() { String::new() } else { format!("LAZYOBJS = {}\n$(LAZYOBJS): LAZYCF = $(LAZYOPT)\n", lazy.join(" ")) };
    let pie = cfg!(target_os = "macos") || std::env::var("TSN_V2_PIE").is_ok_and(|v| !v.is_empty() && v != "0");
    let (pie_cc, pie_ld) = if pie { ("", "") } else { ("-fno-pie", "-no-pie") };
    let site = if pie { "" } else { " -DTSN2_SITELOC -DTSN2_STAB32" }; // (emit_c_site.rs: the position tables then have pointers)
    let pack = if cfg!(target_os = "macos") || std::env::var("TSN_V2_PACK").is_ok_and(|v| v == "0") { "" } else { PACK_SECTIONS };
    if cfg!(target_os = "macos") {
        return format!(
            "# generated by tsn v2 (src/emit_c_split.rs)\nCC ?= clang\nCFLAGS ?= -O1 -ffp-contract=off\nSTACKFLAGS ?= -g1\nFNSEC ?=\nORDERLD ?=\ncomma = ,\nDEBUGSPLIT ?= :\nRT ?= rt\nFRAMES ?=\nUNWIND = :\nUNWADD = :\nPCLOC = :\nPCLOCADD = :\nHOSTCC ?= cc\nPACK ?=\nPACKON =\nPLAIN = $(LINK) -o $@ $(OBJS) rt.o $(LIBS) -lm\nALIGN ?=\nPIE ?=\nPIELD ?= -Wl,-no_fixup_chains\nRTPROF ?=\nRTGEN ?=\nRTPART ?=\nRTI = $(RT)\nRTPGO =\nDEFS = -DTSN2_MULTI{site} {defs}\nHDRS = $(wildcard $(RT)/*.h)\nOBJS = {}\nLAZYOPT ?= -Os\n{lazy_rule}\nLINK = $(CC) $(PIELD) $(LDFLAGS) $(ORDERLD)\n\nprog: $(OBJS) rt.o Makefile\n\t$(PLAIN)\n\n%.o: %.c $(HDRS)\n\t$(CC) $(CFLAGS) $(LAZYCF) $(FRAMES) $(ALIGN) $(PIE) $(STACKFLAGS) $(FNSEC) $(SPLITFLAGS) $(DEFS) -I$(RT) -c $< -o $@\n\nrt.o: $(RT)/tsn2_rt.c $(HDRS) rt.defs\n\t$(CC) $(CFLAGS) $(RTPGO) $(FRAMES) $(PIE) $(SPLITFLAGS) $(DEFS) -DTSN2_RT_IMPL -I$(RTI) -c $(RTI)/tsn2_rt.c -o $@\n{LLVM_PGO}",
            objs.join(" ")
        );
    }
    format!(
        "# generated by tsn v2 (src/emit_c_split.rs)\nCC ?= gcc\nCFLAGS ?= -O1\nSTACKFLAGS ?= -g1\nFNSEC ?= -ffunction-sections\nORDERLD ?= $(if $(findstring --section-ordering-file,$(shell $(CC) -Wl,--help 2>/dev/null)),-Wl$(comma)--section-ordering-file=order.ld)\ncomma = ,\nDEBUGSPLIT ?= objcopy --only-keep-debug $@ $@.debug && objcopy --strip-debug --add-gnu-debuglink=$@.debug $@\nRT ?= rt\nFRAMES ?= $(if $(filter x86_64-%linux-gnu,$(shell $(CC) -dumpmachine)),-DTSN2_UNWIND -DTSN2_PCLOC)\nUNWIND = $(if $(findstring -DTSN2_UNWIND,$(FRAMES)),$(HOSTCC) -O1 -w -I$(RT) -o unwind.tool $(RT)/tsn2_unwind.c && ./unwind.tool $@ unwind.bin,:)\nUNWADD = $(if $(findstring -DTSN2_UNWIND,$(FRAMES)),objcopy --add-section tsn2_unwind=unwind.bin --set-section-flags tsn2_unwind=noload$(comma)readonly --set-section-alignment tsn2_unwind=8 $@,:)\nPCLOC = $(if $(findstring -DTSN2_PCLOC,$(FRAMES)),$(HOSTCC) -O1 -w $(filter -DTSN2_SITELOC,$(DEFS)) -I$(RT) -o pcloc.tool $(RT)/tsn2_pcloc.c && {{ [ -f $@.pk ] && src=$@.pk || src=$@; ./pcloc.tool $$src pcloc.bin; }},:)\nPCLOCADD = $(if $(findstring -DTSN2_PCLOC,$(FRAMES)),[ ! -f pcloc.bin ] || objcopy --add-section tsn2_pcloc=pcloc.bin --set-section-flags tsn2_pcloc=noload$(comma)readonly --set-section-alignment tsn2_pcloc=8 $@,:)\nHOSTCC ?= cc\nPACK ?= {pack}\nPACKON = $(if $(filter -no-pie,$(PIELD)),$(PACK))\nPLAIN = $(LINK) -o $@ $(OBJS) rt.o $(LIBS) -lm\nPACKLINK = {{ $(HOSTCC) -O1 -w -I$(RT) -o pack.tool $(RT)/tsn2_pack.c && $(LINK) -Wl$(comma)-T$(comma)pack1.ld -o $@.pk $(OBJS) rt.o $(LIBS) -lm && $(LINK) -Wl$(comma)-T$(comma)pack2.ld -o $@ $(OBJS) rt.o $(LIBS) -lm && ./pack.tool $@.pk $@ pack.bin $(PACK) || {{ rm -f pack.bin $@.pk; echo pack: not packed; $(PLAIN); }}; }}\nALIGN ?= -falign-jumps=1 -falign-labels=1\nPIE ?= {pie_cc}\nPIELD ?= {pie_ld}\nRTPROF ?=\nRTGEN ?=\nRTPART ?= -fprofile-partial-training\nRTI = $(if $(RTPROF)$(RTGEN),v2,$(RT))\nRTPGO = $(if $(RTGEN),-fprofile-generate -fprofile-update=atomic,$(if $(RTPROF),-fprofile-use -fprofile-correction $(RTPART) -Wno-missing-profile -Wno-error=coverage-mismatch))\nDEFS = -DTSN2_MULTI{site} {defs}\nHDRS = $(wildcard $(RT)/*.h)\nOBJS = {}\nLAZYOPT ?= -Os\n{lazy_rule}\nLINK = $(CC) $(PIELD) $(LDFLAGS) $(if $(RTGEN),-fprofile-generate) $(ORDERLD)\n\nprog: $(OBJS) rt.o Makefile order.ld pack1.ld pack2.ld\n\trm -f pack.bin pcloc.bin $@.pk\n\t$(if $(PACKON),$(PACKLINK),$(PLAIN))\n\t$(UNWIND)\n\t$(PCLOC)\n\trm -f $@.pk pack.bin.raw pack.bin.raw.lzma pcloc.bin.raw pcloc.bin.raw.lzma\n\t$(DEBUGSPLIT)\n\t$(UNWADD)\n\t$(PCLOCADD)\n\t$(if $(PACKON),[ ! -f pack.bin ] || objcopy --add-section tsn2_pack=pack.bin --set-section-flags tsn2_pack=noload$(comma)readonly --set-section-alignment tsn2_pack=8 $@,:)\n\n%.o: %.c $(HDRS)\n\t$(CC) $(CFLAGS) $(LAZYCF) $(FRAMES) $(ALIGN) $(PIE) $(STACKFLAGS) $(FNSEC) $(SPLITFLAGS) $(DEFS) -I$(RT) -c $< -o $@\n\nrt.o: $(RT)/tsn2_rt.c $(HDRS) rt.defs\n\t$(if $(RTPROF)$(RTGEN),ln -sfn $(abspath $(RT)) v2)\n\t$(if $(RTPROF),[ $(RTPROF) -ef rt.gcda ] || cp $(RTPROF) rt.gcda)\n\t$(CC) $(CFLAGS) $(RTPGO) $(FRAMES) $(PIE) $(SPLITFLAGS) $(DEFS) -DTSN2_RT_IMPL -I$(RTI) -c $(RTI)/tsn2_rt.c -o $@\n{LLVM_PGO}",
        objs.join(" ")
    )
}
