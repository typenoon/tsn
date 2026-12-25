//! Class instances as prediction sites (2026-12-08).
//!
//! Sites: per `Class(MakeClass)` a class site (the constructor's function object, `SiteKind::Closure(ctor)`) and a
//! prototype site (`C.prototype`); per `Construct` an instance site. `NK::Meta(s, PROTO)` holds the [[Prototype]] of a
//! prototype / instance site, `NK::Meta(c, PARENT)` the class a class site extends. Those links are site nodes, so a site
//! that escapes takes its prototype chain with it (unknown code can reach and change a prototype through any instance).
//!
//! Transfers (dispatched from predict.rs `transfer`): `Construct` of exactly class sites runs the constructor chain with
//! `this` = the instance site (`super(...)` passes the derived constructor's `this` on and returns it); `DefineMethod` /
//! `DefineField` store into the target's fields; a [[Get]] on an instance reads its own fields and walks the prototype
//! chain (`get_site`). Anything else (callee not a class, a constructor that may return an object, `new.target` used other
//! than for `super()`, `extends` of a non-class) is the generic construct: everything handed over escapes, the result is
//! unknown.
//!
//! Precision for fields: `x: number;` defines `x` as undefined and the constructor then assigns it. The constructor's
//! *init prefix* (`init_of`, a static walk from the entry while `this` is only defined into / written / read back) proves
//! which keys exist before anything can observe the instance; for those keys a read never falls through to the prototype,
//! and a `DefineField(this, k, undefined)` overwritten in the prefix before any read is dropped (nobody can see it).
use super::*;
use crate::hir::MethodKind;
use crate::mir::ClassOp;

/// `NK::Meta` slots
pub(super) const PROTO: u8 = 0;
pub(super) const PARENT: u8 = 1;

/// The class part of the solver's state: fixed at setup (sites, static keys, constructor prefixes).
#[derive(Default)]
pub(super) struct Tab {
    /// class site → (constructor function, prototype site)
    pub class: FxHashMap<u32, (u32, u32)>,
    /// prototype site → its class site
    pub proto_class: FxHashMap<u32, u32>,
    /// instance sites (one per class: every object a `new C(...)` makes, `this` in C's constructor chain)
    pub inst: FxHashSet<u32>,
    /// class site → its instance site
    pub inst_of: FxHashMap<u32, u32>,
    /// constant key of a DefineMethod / DefineField / GetSuper instruction: (function, dst) → key
    pub key: FxHashMap<(u32, ValId), String>,
    /// keys the class body defines on a prototype site (methods, accessors, `constructor`) / on a class site (statics)
    pub proto_keys: FxHashMap<u32, FxHashSet<String>>,
    pub static_keys: FxHashMap<u32, FxHashSet<String>>,
    /// (class site, static key): how many DefineMethod instructions define it; (function, dst) of each → its class site
    pub static_defs: FxHashMap<(u32, String), u32>,
    pub static_def_at: FxHashMap<(u32, ValId), u32>,
    /// the accessor keys among those (get / set): a read calls the getter, a write the setter, with the receiver
    pub accessor_keys: FxHashMap<u32, FxHashSet<String>>,
    /// the accessor keys with a getter (a setter-only accessor reads as undefined)
    pub getter_keys: FxHashMap<u32, FxHashSet<String>>,
    /// per constructor function
    pub init: FxHashMap<u32, Init>,
    /// private names (their declarations) of accessors / of methods
    pub priv_acc: FxHashSet<DeclId>,
    pub priv_method: FxHashSet<DeclId>,
    /// class sites whose class is evaluated at most once (so are their private names)
    pub once: FxHashSet<u32>,
    /// DefineField / PrivAdd instructions whose undefined is overwritten before anything can read it: (function, dst)
    pub shadowed: FxHashSet<(u32, ValId)>,
    /// typed arrays (predict_ta.rs): instance site → its elements, its element kind; the native call that makes one → the site
    pub ta_elems: FxHashMap<u32, AV>,
    pub ta_kind: FxHashMap<u32, u32>,
    pub ta_made: FxHashMap<(u32, ValId), u32>,
    /// DataView instance sites (predict_ta.rs)
    pub dv_sites: FxHashSet<u32>,
    /// built-in TypedArray / DataView class sites (predict_ta.rs)
    pub ta_ctors: FxHashSet<u32>,
    /// built-in TypedArray / DataView class site → user-code fresh instance site (predict_ta.rs)
    pub ta_fresh: FxHashMap<u32, u32>,
    /// a function defined on a class's prototype → the class site; (prototype site, key) → the method's function (predict_contract.rs)
    pub method_class: FxHashMap<u32, u32>,
    pub proto_meth: FxHashMap<(u32, String), u32>,
    /// keys some constructor defines as undefined without overwriting them in its prefix (`field_ok`)
    pub undef_def: FxHashSet<String>,
    /// field checks the solve found the program's own code breaks (`bad_fields`): (declaring constructor, key)
    pub bad_fields: FxHashSet<(u64, String)>,
    /// constructor functions (`fctor_sites`): closure site → (function, prototype site, instance site)
    pub fctor: FxHashMap<u32, (u32, u32, u32)>,
    /// their prototype sites / instance sites → the closure site
    pub fproto: FxHashMap<u32, u32>,
    pub finst: FxHashMap<u32, u32>,
    /// constructor function → its init prefix's keys (`init_of`): every object `new F` makes has them as own data
    /// properties before anything can see it, unless a [[Set]] of the prefix met a setter (`fsite_get`)
    pub finit: FxHashMap<u32, Vec<String>>,
    /// constructor function → guards required for its `finit` prefix (instanceof skip / helper `.call` or `.apply`)
    pub finit_guards: FxHashMap<u32, FInitGuards>,
    /// `(ctor_fn, helper_fn)` where `helper_fn` runs during `ctor_fn`'s init prefix (excluded from proven `finst_slot`)
    pub finit_helpers: FxHashSet<(u32, u32)>,
    /// function → all its closure sites (`SiteKind::Closure(f)`)
    pub fn_sites: FxHashMap<u32, Vec<u32>>,
    /// reverse index of `inst_of`: instance site → min class site (O(1) lookup)
    pub class_of_inst: FxHashMap<u32, u32>,
    /// reverse index of `fctor`: constructor function → instance sites (O(1) lookup)
    pub fctor_by_fn: FxHashMap<u32, Vec<u32>>,
}

#[derive(Clone, Default, Debug)]
pub(super) struct FInitGuards {
    pub instanceof_self: bool,
    pub helpers: Vec<(u32, &'static str)>,
}

/// Constructor functions (REPORT-v2slow §6): a function declaration / expression is a constructor too — `function F(a) {
/// this.k = a }`, `F.prototype.m = function () {...}`, `new F(1)` — the way classes were written before `class` (bn.js,
/// jsbn, qrcode, most of npm's older code). Per closure site of such a function: a prototype site (the object `F.prototype`
/// starts as) and an instance site (every object a `new F(...)` makes, `this` in F then). Unlike a class:
///  - `F.prototype` is an ordinary writable property: an instance's [[Prototype]] is whatever the property ever held
///    (`protos`: read from the closure site's field, so `F.prototype = new G()` / `= G.prototype` chains are followed when
///    the value is a prototype or instance site of these, unknown otherwise);
///  - methods are stores (`F.prototype.m = ...`) that happen some time after the function exists: a key of a prototype or
///    instance site is never certain, every lookup also goes on up the chain (ending at Object.prototype: undefined);
///  - F may also be called (`F.call(this, ...)`, `F(...)`): `this` is then what the call passes, as for any function;
///  - F may return an object: the result of `new F` is then that object or the instance.
/// No layout is predicted for these (no NewInst / InstSlot / direct method call): only the values — what a field holds, which
/// functions a method call reaches — with accesses through the caches as before.
pub(super) fn fctor_sites(funcs: &[mir::Func], fidx: &FxHashMap<DeclId, u32>, sites: &mut Vec<SiteKind>, t: &mut Tab) {
    for s in 0..sites.len() as u32 {
        if let SiteKind::Closure(f) = sites[s as usize] {
            t.fn_sites.entry(f).or_default().push(s);
        }
    }
    let fixed = FixedFns::build(funcs, fidx);
    for c in 0..sites.len() as u32 {
        let SiteKind::Closure(f) = sites[c as usize] else { continue };
        let func = &funcs[f as usize];
        if func.kind != FnKind::Normal || func.gk != crate::hir::GenKind::None || t.class.contains_key(&c) {
            continue;
        }
        let p = sites.len() as u32;
        sites.push(SiteKind::Obj(None, Vec::new()));
        let inst = sites.len() as u32;
        sites.push(SiteKind::Obj(None, Vec::new()));
        t.fctor.insert(c, (f, p, inst));
        t.fctor_by_fn.entry(f).or_default().push(inst);
        t.fproto.insert(p, c);
        t.finst.insert(inst, c);
        if !t.finit.contains_key(&f) {
            let (keys, guards, helpers) = fctor_init_of(f, funcs, &fixed);
            if !keys.is_empty() && (guards.instanceof_self || !guards.helpers.is_empty()) {
                t.finit_guards.insert(f, guards);
            }
            for h in helpers {
                t.finit_helpers.insert((f, h));
            }
            t.finit.insert(f, keys);
        }
    }
}

/// The function object of a constructor function comes to be (MakeClosure / FuncObj): `F.prototype` is its prototype site,
/// whose `constructor` is F.
pub(super) fn fctor_seed(g: &mut G, c: u32) {
    if let Some(&(_, p, _)) = g.cls.fctor.get(&c) {
        let kp = g.key("prototype");
        g.flow(NK::Field(c, kp), &AV::site(p));
        let kc = g.key("constructor");
        g.flow(NK::Field(p, kc), &AV::site(c));
    }
}

pub(super) fn is_fsite(t: &Tab, s: u32) -> bool {
    t.fproto.contains_key(&s) || t.finst.contains_key(&s)
}

/// The [[Prototype]]s of site s, and whether Object.prototype is one of them (a class's prototype / instance site: its
/// `PROTO` link, none = Object.prototype; an instance of a constructor function: what `F.prototype` held, a primitive there
/// = Object.prototype; its prototype site: Object.prototype).
fn protos<R: Rd>(r: &mut R, s: u32) -> (AV, bool) {
    if let Some(&c) = r.tab().finst.get(&s) {
        let v = field(r, c, "prototype");
        let obj = v.prim != 0;
        return (v, obj);
    }
    let v = r.rd(NK::Meta(s, PROTO));
    let obj = v.objs.is_empty();
    (v, obj)
}

/// [[Get]] of k on a prototype / instance site of a constructor function: its own property or further up (no key is certain).
fn fsite_get<R: Rd>(r: &mut R, s: u32, k: &str, depth: u32) -> Found {
    let val = field(r, s, k);
    // (an escaped site may hold a getter unknown code defined; Top in a followed one is a stored value: accessors are only
    // defined by code that makes the site escape)
    let mut v = Found { unk: val.top && r.escaped(s), val, ..Found::default() };
    if fsite_certain(r, s, k) {
        return v; // an own data property of every instance: the chain is never reached
    }
    let up = chain(r, s, k, depth);
    v.join(&up);
    v
}

fn finit_ok<R: Rd>(r: &mut R, c: u32, f: u32) -> bool {
    let Some(gd) = r.tab().finit_guards.get(&f).cloned() else { return true };
    if gd.instanceof_self {
        if r.escaped(c) || !field(r, c, "@@hasInstance").is_empty() {
            return false;
        }
        let pv = field(r, c, "prototype");
        if pv.top || pv.prim != 0 || pv.objs.is_empty() {
            return false;
        }
    }
    for (hf, m) in gd.helpers {
        let Some(sites) = r.tab().fn_sites.get(&hf).cloned() else { return false };
        if sites.is_empty() {
            return false;
        }
        let up = objproto(r, m);
        if up.unk || up.val != AV::prim(P_UNDEF) {
            return false;
        }
        for hs in sites {
            if r.escaped(hs) || !field(r, hs, m).is_empty() {
                return false;
            }
        }
    }
    true
}

/// k is own on every object of instance site s: a key of its constructor's init prefix (`finit`) whose store there created
/// an own property — no setter or read-only key on the instances' prototype chain took it (`chain_setters`: None, which
/// also covers prototypes unknown code may have changed and Object.prototype's accessors). Deleting k makes s escape.
fn fsite_certain<R: Rd>(r: &mut R, s: u32, k: &str) -> bool {
    let Some(&c) = r.tab().finst.get(&s) else { return false };
    let Some(&(f, _, _)) = r.tab().fctor.get(&c) else { return false };
    if !r.tab().finit.get(&f).is_some_and(|ks| ks.iter().any(|x| x == k)) || !finit_ok(r, c, f) {
        return false;
    }
    chain_setters(r, s, k, 0).is_none()
}

/// A read check of a declared `number` field (types.rs `Kind::Field`, hir_types.rs `field_num`) is used by the solve
/// (taken as a number, checked) only when the declaring class's constructor stores the key in its init prefix, with a value
/// other than the constant undefined, nothing reads it before that, and no constructor of the program defines the key as
/// undefined without overwriting it in its prefix (a subclass's `k: number` assigned late). Else the point is nothing.
pub(super) fn field_ok(t: &Tab, fidx: &FxHashMap<DeclId, u32>, c: &crate::types::TChk) -> bool {
    let Some((owner, k)) = &c.field else { return true };
    let Some(init) = fidx.get(&DeclId(*owner)).and_then(|f| t.init.get(f)) else { return false };
    init.keys.contains(k) && !init.undef.contains(k) && !t.undef_def.contains(k) && !t.bad_fields.contains(&(*owner, k.clone()))
}

/// The declared `number` fields (declaring constructor, key) whose read checks the solve uses (`field_ok`, after the solve):
/// their slots get the kind TSN2_SK_NUM in the instances NewInst makes (rt/tsn2_kind.h; FuncPred::kinds).
pub(super) fn num_fields(g: &G) -> FxHashSet<(u64, String)> {
    g.funcs
        .iter()
        .flat_map(|f| f.blocks.iter().flat_map(|b| b.insts.iter()))
        .filter_map(|i| match &i.op {
            Op::TypeChk(_, c) if c.field.is_some() && field_ok(&g.cls, &g.fidx, c) => c.field.clone(),
            _ => None,
        })
        .collect()
}

/// Write-side slot kinds: types.rs `slot_kind`.
pub(super) fn slot_kind_on() -> bool {
    crate::types::slot_kind()
}

/// The field checks in use (`field_ok`) that the solved program's own code breaks, with the functions holding them: the
/// program stores something other than a number as the key of an instance of the declaring class or a subclass (a store
/// the solve sees: `(o as any).k = "x"`, Object.assign, a computed key), deletes the key (`delete o.k`, Reflect.deleteProperty,
/// Object.defineProperty with that name anywhere), or hands instances / the prototype of such a class or of an ancestor to
/// Object.create / setPrototypeOf / `__proto__`. Stores the solve does not see (code it does not model) stay type lies: the
/// check throws. Assume-guarantee as the module variables (predict.rs `solve_program`): the checks start trusted, each one
/// found broken is dropped and the solve goes on.
pub(super) fn bad_fields(g: &G) -> Vec<((u64, String), Vec<u32>)> {
    let mut used: FxHashMap<(u64, String), Vec<u32>> = FxHashMap::default();
    let mut deleted: FxHashSet<&str> = FxHashSet::default();
    for (fi, f) in g.funcs.iter().enumerate() {
        let strs: FxHashMap<ValId, &str> = f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| if let Op::Const(Const::Str(x)) = &i.op { Some((i.dst, x.as_str())) } else { None }).collect();
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            match &i.op {
                Op::TypeChk(_, c) if c.field.is_some() && field_ok(&g.cls, &g.fidx, c) => {
                    let e = used.entry(c.field.clone().unwrap()).or_default();
                    if e.last() != Some(&(fi as u32)) {
                        e.push(fi as u32);
                    }
                }
                Op::Prim(Prim::Delete, xs) => {
                    if let Some(k) = xs.get(1).and_then(|x| strs.get(x)) {
                        deleted.insert(k);
                    }
                }
                // Reflect.deleteProperty(o, "k"), Object.defineProperty(o, "k", d) (an accessor, or a non-number value)
                Op::CallMethod(_, m, args, _) if m == "deleteProperty" || m == "defineProperty" => {
                    args.iter().filter_map(|x| strs.get(x)).for_each(|k| {
                        deleted.insert(k);
                    });
                }
                _ => {}
            }
        }
    }
    if used.is_empty() {
        return Vec::new();
    }
    let dynamic = super::contract::dynamic_classes(g);
    let mut kids: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    for &c in g.cls.class.keys() {
        if let Some(p) = super::contract::parent(g, c) {
            kids.entry(p).or_default().push(c);
        }
    }
    let mut out: Vec<((u64, String), Vec<u32>)> = Vec::new();
    for (fk, fs) in used {
        let (owner, k) = &fk;
        let bad = deleted.contains(k.as_str()) || {
            let ct = g.fidx.get(&DeclId(*owner)).copied();
            let roots: Vec<u32> = g.cls.class.iter().filter(|(_, v)| Some(v.0) == ct).map(|(&c, _)| c).collect();
            let mut fam = roots.clone();
            let mut i = 0;
            while i < fam.len() && fam.len() < 4096 {
                fam.extend(kids.get(&fam[i]).cloned().unwrap_or_default());
                i += 1;
            }
            // (an instance of an ancestor given another prototype runs this class's methods without its fields)
            let mut anc = roots.iter().flat_map(|&c| {
                let mut x = Vec::new();
                let mut y = c;
                while let Some(p) = super::contract::parent(g, y).filter(|_| x.len() < 64) {
                    x.push(p);
                    y = p;
                }
                x
            });
            let ki = g.key_ix.get(k.as_str()).copied();
            anc.any(|c| dynamic.contains(&c)) || fam.iter().any(|c| {
                if dynamic.contains(c) {
                    return true;
                }
                let Some(&s) = g.cls.inst_of.get(c) else { return false };
                let not_num = |n: NK| g.nid.get(&n).is_some_and(|&n| {
                    let a = &g.nodes[n as usize];
                    a.top || !a.objs.is_empty() || a.prim & !P_NUM != 0
                });
                ki.is_some_and(|ki| not_num(NK::Field(s, ki))) || not_num(NK::Dyn(s))
            })
        };
        if bad {
            out.push((fk, fs));
        }
    }
    out.sort();
    out
}

/// What a constructor does to `this` before anything can observe it.
#[derive(Clone, Default, Debug)]
pub(super) struct Init {
    /// new.target is only handed to super()
    pub nt_ok: bool,
    /// keys added to `this` in the init prefix, in insertion order
    pub keys: Vec<String>,
    /// the whole body is that prefix (it returns without `this` being observed)
    pub closed: bool,
    pub derived: bool,
    /// every `return` gives undefined or the constructor's own `this`
    pub own_this: bool,
    /// keys of `keys` that hold undefined at the end of the prefix, or were read while they did (`field_ok`)
    pub undef: FxHashSet<String>,
}

/// The key a private name stands for in `Init::keys` (the slot it takes).
pub(super) fn priv_key(d: DeclId) -> String {
    format!("\u{0}#{:016x}", d.0)
}
fn is_priv(k: &str) -> bool {
    k.starts_with("\u{0}#")
}

/// Blocks of `f` that run at most once per call: not on a cycle.
pub(super) fn acyclic(f: &mir::Func) -> Vec<bool> {
    let succ: Vec<Vec<usize>> = f.blocks.iter().map(|b| mir::edges(b).iter().map(|e| e.0 as usize).collect()).collect();
    (0..f.blocks.len())
        .map(|b| {
            let mut seen = vec![false; f.blocks.len()];
            let mut work = succ[b].clone();
            while let Some(x) = work.pop() {
                if x == b {
                    return false;
                }
                if !std::mem::replace(&mut seen[x], true) {
                    work.extend(&succ[x]);
                }
            }
            true
        })
        .collect()
}

/// Setup: the class, prototype and instance sites (after the other sites, in function then instruction order) and the
/// static facts.
pub(super) fn sites(funcs: &[mir::Func], fidx: &FxHashMap<DeclId, u32>, sites: &mut Vec<SiteKind>, site_at: &mut FxHashMap<(u32, ValId), u32>) -> Tab {
    let mut t = Tab::default();
    for (fi, f) in funcs.iter().enumerate() {
        let fi = fi as u32;
        let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            def.insert(i.dst, &i.op);
        }
        // cells stored once, with a class value (the class binding inside its own body)
        let mut cell_stores: FxHashMap<ValId, Vec<ValId>> = FxHashMap::default();
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            if let Op::StoreCell(c, x) = &i.op {
                cell_stores.entry(*c).or_default().push(*x);
            }
        }
        let class_val = |x: ValId| -> Option<ValId> {
            match def.get(&x) {
                Some(Op::Class(ClassOp::MakeClass { .. }, _)) => Some(x),
                Some(Op::LoadCell(c)) => match cell_stores.get(c).map(|v| v.as_slice()) {
                    Some([y]) if matches!(def.get(y), Some(Op::Class(ClassOp::MakeClass { .. }, _))) => Some(*y),
                    _ => None,
                },
                _ => None,
            }
        };
        let mut class_site: FxHashMap<ValId, u32> = FxHashMap::default();
        let mut once: Option<Vec<bool>> = None;
        for (bi, i) in f.blocks.iter().enumerate().flat_map(|(bi, b)| b.insts.iter().map(move |i| (bi, i))) {
            match &i.op {
                Op::Class(ClassOp::PrivAddAccessor(d), _) => {
                    t.priv_acc.insert(*d);
                }
                Op::Class(ClassOp::PrivAdd { method: true, name }, _) => {
                    t.priv_method.insert(*name);
                }
                Op::Class(ClassOp::MakeClass { derived }, xs) => {
                    if let Some(Op::MakeClosure(d, _)) = xs.first().and_then(|x| def.get(x))
                        && let Some(&ct) = fidx.get(d)
                    {
                        let c = sites.len() as u32;
                        site_at.insert((fi, i.dst), c);
                        sites.push(SiteKind::Closure(ct));
                        let p = sites.len() as u32;
                        sites.push(SiteKind::Obj(None, Vec::new()));
                        let inst = sites.len() as u32;
                        sites.push(SiteKind::Obj(None, Vec::new()));
                        t.inst.insert(inst);
                        t.inst_of.insert(c, inst);
                        t.class_of_inst.entry(inst).and_modify(|x| *x = (*x).min(c)).or_insert(c);
                        t.class.insert(c, (ct, p));
                        if f.is_init && once.get_or_insert_with(|| acyclic(f))[bi] {
                            t.once.insert(c);
                        }
                        t.proto_class.insert(p, c);
                        t.proto_keys.entry(p).or_default().insert("constructor".into());
                        class_site.insert(i.dst, c);
                        let (init, shadowed) = init_of(&funcs[ct as usize], *derived, false);
                        // DefineFields of undefined the prefix does not overwrite (or still undefined at its end)
                        let ctf = &funcs[ct as usize];
                        let cdef: FxHashMap<ValId, &Op> = ctf.blocks.iter().flat_map(|b| b.insts.iter()).map(|i| (i.dst, &i.op)).collect();
                        for j in ctf.blocks.iter().flat_map(|b| b.insts.iter()) {
                            if let Op::Class(ClassOp::DefineField, ys) = &j.op
                                && matches!(cdef.get(&ys[2]), Some(Op::Const(Const::Undef)))
                                && !shadowed.contains(&j.dst)
                                && let Some(Op::Const(Const::Str(k))) = cdef.get(&ys[1])
                                && (!init.keys.contains(k) || init.undef.contains(k))
                            {
                                t.undef_def.insert(k.clone());
                            }
                        }
                        t.init.insert(ct, init);
                        t.shadowed.extend(shadowed.into_iter().map(|d| (ct, d)));
                    }
                }
                Op::Class(op @ (ClassOp::DefineMethod { .. } | ClassOp::DefineField | ClassOp::GetSuper), xs) => {
                    let Some(Op::Const(Const::Str(k))) = xs.get(1).and_then(|x| def.get(x)) else { continue };
                    t.key.insert((fi, i.dst), k.clone());
                    let ClassOp::DefineMethod { kind, .. } = op else { continue };
                    // a method / accessor of the class body: on the class (static) or on its prototype
                    let target = if let Some(c) = class_val(xs[0]).and_then(|cv| class_site.get(&cv)) {
                        t.static_keys.entry(*c).or_default().insert(k.clone());
                        *t.static_defs.entry((*c, k.clone())).or_default() += 1;
                        t.static_def_at.insert((fi, i.dst), *c);
                        Some(*c)
                    } else if let Some(Op::GetProp(x, pk)) = def.get(&xs[0])
                        && pk == "prototype"
                        && let Some(c) = class_val(*x).and_then(|cv| class_site.get(&cv))
                    {
                        let p = t.class[c].1;
                        t.proto_keys.entry(p).or_default().insert(k.clone());
                        if let Some(Op::MakeClosure(d, _)) = xs.get(2).and_then(|x| def.get(x))
                            && let Some(&mf) = fidx.get(d)
                        {
                            t.method_class.entry(mf).or_insert(*c);
                            if matches!(kind, MethodKind::Method) {
                                t.proto_meth.insert((p, k.clone()), mf);
                            }
                        }
                        Some(p)
                    } else {
                        None
                    };
                    if let Some(s) = target
                        && !matches!(kind, MethodKind::Method)
                    {
                        t.accessor_keys.entry(s).or_default().insert(k.clone());
                        if matches!(kind, MethodKind::Getter) {
                            t.getter_keys.entry(s).or_default().insert(k.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    t
}

/// The constructor's init prefix (see the module comment) and the DefineFields of undefined it overwrites.
/// `throw_arms` (constructor functions, `finit`): a branch whose one arm only throws (argument checks: `if (!size) throw
/// new Error(...)`) does not end the prefix; the walk goes on along the other arm (the throwing arm never hands out the
/// object: it neither reads `this` nor throws it).
fn init_of(f: &mir::Func, derived: bool, throw_arms: bool) -> (Init, Vec<ValId>) {
    let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
    for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
        def.insert(i.dst, &i.op);
    }
    // new.target: only the new-target operand of super()
    let nts: FxHashSet<ValId> = f.blocks.iter().flat_map(|b| b.insts.iter()).filter(|i| matches!(i.op, Op::NewTarget)).map(|i| i.dst).collect();
    let mut nt_ok = true;
    for b in &f.blocks {
        for i in &b.insts {
            let ops = operands(&i.op);
            if !ops.iter().any(|x| nts.contains(x)) {
                continue;
            }
            let ok = matches!(&i.op, Op::Construct(_, args, nt, text) if text == "Super constructor" && nts.contains(nt) && !args.iter().any(|a| nts.contains(a)))
                && ops.iter().filter(|x| nts.contains(x)).count() == 1;
            nt_ok &= ok;
        }
        for (_, a) in mir::edges(b) {
            nt_ok &= !a.iter().any(|x| nts.contains(x));
        }
        if let Term::Return(x) | Term::Throw(x, _, _) = &b.term {
            nt_ok &= !nts.contains(x);
        }
    }
    // the private names of fields this constructor adds
    let fields: FxHashSet<DeclId> = f.blocks.iter().flat_map(|b| b.insts.iter()).filter_map(|i| if let Op::Class(ClassOp::PrivAdd { method: false, name }, _) = &i.op { Some(*name) } else { None }).collect();
    let mut this_vals: FxHashSet<ValId> = FxHashSet::default();
    let mut keys: Vec<String> = Vec::new();
    let mut undef_def: FxHashMap<String, ValId> = FxHashMap::default();
    let mut shadowed: Vec<ValId> = Vec::new();
    // keys holding undefined now, and keys read while they did
    let mut undef_now: FxHashSet<String> = FxHashSet::default();
    let mut early: FxHashSet<String> = FxHashSet::default();
    let is_undef = |x: ValId| matches!(def.get(&x), Some(Op::Const(Const::Undef)));
    let mut closed = false;
    let mut seen = vec![false; f.blocks.len()];
    let mut bi = 0usize;
    'walk: loop {
        if seen[bi] {
            break;
        }
        seen[bi] = true;
        let b = &f.blocks[bi];
        for i in &b.insts {
            if matches!(i.exc, mir::Exc::To(..)) {
                break 'walk; // a handler could reach the rest of the body without the stores before it
            }
            let ops = operands(&i.op);
            let uses_this = ops.iter().any(|x| this_vals.contains(x));
            let key = |x: ValId| match def.get(&x) {
                Some(Op::Const(Const::Str(k))) => Some(k.clone()),
                _ => None,
            };
            match &i.op {
                // (a derived class without a constructor: the runtime's super(...args) has bound `this` before the body —
                // the field initializers — runs, emit_c.rs ClassDerivedDefault)
                Op::This if !derived || f.kind == FnKind::ClassDerivedDefault => {
                    this_vals.insert(i.dst);
                }
                Op::Class(ClassOp::BindThis, _) if derived => {
                    this_vals.insert(i.dst);
                }
                Op::Class(ClassOp::CheckThis, xs) if this_vals.contains(&xs[0]) => {
                    this_vals.insert(i.dst);
                }
                Op::Class(ClassOp::DefineField, xs) if this_vals.contains(&xs[0]) && !this_vals.contains(&xs[1]) && !this_vals.contains(&xs[2]) => {
                    let Some(k) = key(xs[1]) else { break 'walk };
                    if !keys.contains(&k) {
                        keys.push(k.clone());
                    }
                    if is_undef(xs[2]) {
                        undef_now.insert(k.clone());
                    } else {
                        undef_now.remove(&k);
                    }
                    if matches!(def.get(&xs[2]), Some(Op::Const(Const::Undef))) {
                        undef_def.insert(k, i.dst);
                    } else {
                        undef_def.remove(&k);
                    }
                }
                Op::SetProp(o, k, x) if this_vals.contains(o) && !this_vals.contains(x) => {
                    if !keys.contains(k) {
                        keys.push(k.clone());
                    }
                    if is_undef(*x) {
                        undef_now.insert(k.clone());
                    } else {
                        undef_now.remove(k);
                    }
                    if let Some(d) = undef_def.remove(k) {
                        shadowed.push(d);
                    }
                }
                // a private name's slot
                Op::Class(ClassOp::PrivAdd { name, .. }, xs) if this_vals.contains(&xs[0]) && !this_vals.contains(&xs[2]) => {
                    let k = priv_key(*name);
                    keys.push(k.clone());
                    if matches!(def.get(&xs[2]), Some(Op::Const(Const::Undef))) {
                        undef_def.insert(k, i.dst);
                    }
                }
                Op::Class(ClassOp::PrivAddAccessor(name), xs) if this_vals.contains(&xs[0]) => keys.push(priv_key(*name)),
                Op::Class(ClassOp::PrivSet(name), xs) if this_vals.contains(&xs[0]) && !this_vals.contains(&xs[2]) && fields.contains(name) && keys.contains(&priv_key(*name)) => {
                    if let Some(d) = undef_def.remove(&priv_key(*name)) {
                        shadowed.push(d);
                    }
                }
                Op::Class(ClassOp::PrivGet(name), xs) if this_vals.contains(&xs[0]) && fields.contains(name) && keys.contains(&priv_key(*name)) => {
                    undef_def.remove(&priv_key(*name));
                }
                // reading back a key already added (a read of the undefined keeps that store)
                Op::GetProp(o, k) if this_vals.contains(o) && keys.contains(k) => {
                    if undef_now.contains(k) {
                        early.insert(k.clone());
                    }
                    undef_def.remove(k);
                }
                _ if !uses_this => {}
                _ => break 'walk, // `this` observed
            }
        }
        let dies = |t: mir::BlockId, this_vals: &FxHashSet<ValId>| {
            let tb = &f.blocks[t as usize];
            tb.params.is_empty()
                && matches!(&tb.term, Term::Throw(x, _, _) if !this_vals.contains(x))
                // (another read of `this` there is an Op::This of its own)
                && tb.insts.iter().all(|i| !matches!(i.exc, mir::Exc::To(..)) && !matches!(i.op, Op::This | Op::Class(..)) && !operands(&i.op).iter().any(|x| this_vals.contains(x)))
        };
        match &b.term {
            Term::Jump(t, a) if !a.iter().any(|x| this_vals.contains(x)) => bi = *t as usize,
            Term::Return(_) => {
                closed = true;
                break;
            }
            Term::Branch(c, t, ta, e, ea) if throw_arms && !this_vals.contains(c) && !ta.iter().chain(ea.iter()).any(|x| this_vals.contains(x)) => {
                if dies(*e, &this_vals) {
                    bi = *t as usize;
                } else if dies(*t, &this_vals) {
                    bi = *e as usize;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    undef_now.extend(early);
    (Init { nt_ok, keys, closed, derived, own_this: returns_this(f, &def), undef: undef_now }, shadowed)
}

/// Every `return` of constructor `f` gives undefined or its own `this` (so `new` makes the object it allocated, whatever
/// objects the function's `this` was in other calls).
fn returns_this(f: &mir::Func, def: &FxHashMap<ValId, &Op>) -> bool {
    let mut seen: FxHashSet<ValId> = FxHashSet::default();
    let mut work: Vec<ValId> = f.blocks.iter().filter_map(|b| if let Term::Return(x) = b.term { Some(x) } else { None }).collect();
    while let Some(v) = work.pop() {
        if !seen.insert(v) {
            continue;
        }
        match def.get(&v) {
            Some(Op::Const(Const::Undef) | Op::This | Op::Class(ClassOp::BindThis | ClassOp::CheckThis, _)) => {}
            // (an object returned, else `this`)
            Some(Op::Class(ClassOp::DerivedResult, xs)) if matches!(def.get(&xs[0]), Some(Op::Const(Const::Undef))) => {}
            Some(_) => return false,
            None => {
                let Some((bi, k)) = f.blocks.iter().enumerate().find_map(|(bi, b)| b.params.iter().position(|&p| p == v).map(|k| (bi, k))) else { return false };
                for b in &f.blocks {
                    work.extend(mir::edges(b).iter().filter(|(t, _)| *t as usize == bi).map(|(_, a)| a[k]));
                }
            }
        }
    }
    true
}

/// Fact access during the solve (records the reader) or after it (`Peek`: plain node values).
pub(super) trait Rd {
    fn rd(&mut self, k: NK) -> AV;
    fn kix(&mut self, k: &str) -> Option<u32>;
    fn tab(&self) -> &Tab;
    fn escaped(&self, s: u32) -> bool;
    /// the keys of site s when it is an object literal's (not an instance / prototype site, not a typed array), with
    /// constructor functions on
    fn literal_keys(&self, s: u32) -> Option<Vec<String>>;
}
fn literal_keys_of(g: &G, s: u32) -> Option<Vec<String>> {
    if !g.opts.fctor || g.cls.inst.contains(&s) || g.cls.proto_class.contains_key(&s) || is_fsite(&g.cls, s) || g.cls.ta_elems.contains_key(&s) {
        return None;
    }
    match &g.sites[s as usize] {
        SiteKind::Obj(_, keys) => Some(keys.clone()),
        _ => None,
    }
}
impl Rd for G<'_> {
    fn rd(&mut self, k: NK) -> AV {
        self.read(k)
    }
    fn kix(&mut self, k: &str) -> Option<u32> {
        Some(self.key(k))
    }
    fn tab(&self) -> &Tab {
        &self.cls
    }
    fn escaped(&self, s: u32) -> bool {
        self.esc[s as usize]
    }
    fn literal_keys(&self, s: u32) -> Option<Vec<String>> {
        literal_keys_of(self, s)
    }
}
pub(super) struct Peek<'a, 'b>(pub &'a G<'b>);
impl Rd for Peek<'_, '_> {
    fn rd(&mut self, k: NK) -> AV {
        let g = self.0;
        let mut v = g.nid.get(&k).map(|&n| g.nodes[n as usize].clone()).unwrap_or_default();
        if let Some(s) = g.site_of(k)
            && g.esc[s as usize]
        {
            v.join(&AV::top());
        }
        v
    }
    fn kix(&mut self, k: &str) -> Option<u32> {
        self.0.key_ix.get(k).copied()
    }
    fn tab(&self) -> &Tab {
        &self.0.cls
    }
    fn escaped(&self, s: u32) -> bool {
        self.0.esc[s as usize]
    }
    fn literal_keys(&self, s: u32) -> Option<Vec<String>> {
        literal_keys_of(self.0, s)
    }
}

const MAX_DEPTH: u32 = 16;

/// The field an accessor function is kept in (any string can be a property name, so a program's own property of this name
/// would only add values to the accessor's facts: imprecise, never wrong).
fn acc_key(get: bool, k: &str) -> String {
    format!("\u{0}{} {k}", if get { "get" } else { "set" })
}

fn is_accessor<R: Rd>(r: &R, s: u32, k: &str) -> bool {
    r.tab().accessor_keys.get(&s).is_some_and(|ks| ks.contains(k))
}

fn field<R: Rd>(r: &mut R, s: u32, k: &str) -> AV {
    let mut v = match r.kix(k) {
        Some(ki) => r.rd(NK::Field(s, ki)),
        None => AV::default(),
    };
    let d = r.rd(NK::Dyn(s));
    v.join(&d);
    v
}

/// A lookup's result: data values found, and getter functions found (called with the receiver by the caller). `unk`: unknown
/// code may run with the receiver (an unmodeled prototype, an accessor the program may have defined on Object.prototype,
/// `__proto__`, which hands out the prototype): the caller makes it escape.
#[derive(Default)]
pub(super) struct Found {
    pub val: AV,
    pub getters: AV,
    pub unk: bool,
    /// the lookup may reach one of Object.prototype's own built-in methods (its Top in `val`; `inherited_call`)
    pub objb: bool,
}
impl Found {
    fn join(&mut self, o: &Found) {
        self.val.join(&o.val);
        self.getters.join(&o.getters);
        self.unk |= o.unk;
        self.objb |= o.objb;
    }
}

/// predict_inc.rs hook: instruction `at` (of a function changed by inlining) copies `orig`: the same class site and static
/// facts (a site shared by both instructions is a coarser abstraction of the same objects: sound).
pub(super) fn copy_facts(g: &mut G, at: (u32, ValId), orig: (u32, ValId)) {
    if let Some(k) = g.cls.key.get(&orig).cloned() {
        g.cls.key.insert(at, k);
    }
    if g.cls.shadowed.contains(&orig) {
        g.cls.shadowed.insert(at);
    }
    if let Some(&s) = g.site_at.get(&orig)
        && g.cls.class.contains_key(&s)
    {
        g.site_at.insert(at, s);
    }
}

/// [[Get]] of k on the [[Prototype]] chain of site s (an instance or prototype site).
fn chain<R: Rd>(r: &mut R, s: u32, k: &str, depth: u32) -> Found {
    let (protos, objp) = protos(r, s);
    if protos.top || depth > MAX_DEPTH {
        return Found { val: AV::top(), unk: true, ..Found::default() };
    }
    let mut v = if objp { objproto(r, k) } else { Found::default() };
    for &p in &protos.objs {
        let x = if r.tab().proto_class.contains_key(&p) {
            proto_get(r, p, k, depth + 1)
        } else if is_fsite(r.tab(), p) {
            fsite_get(r, p, k, depth + 1)
        } else if let Some(lit) = r.literal_keys(p) {
            // an object literal as the prototype (`F.prototype = { m: function () {...} }`): its own property, or — a key
            // the literal does not spell — also Object.prototype's (a literal's [[Prototype]]; `get_site` in predict.rs)
            let val = field(r, p, k);
            let mut x = Found { unk: val.top && r.escaped(p), val, ..Found::default() };
            if !lit.iter().any(|x| x == k) {
                let up = objproto(r, k);
                x.join(&up);
            }
            x
        } else {
            Found { val: AV::top(), unk: true, ..Found::default() }
        };
        v.join(&x);
    }
    v
}

/// [[Get]] of k at Object.prototype (predict.rs `inherited_obj`): undefined, or Top for its own keys and the keys the
/// program may have written there; with accessors possibly defined there (`INH_ALL`) the caller makes the receiver escape.
fn objproto<R: Rd>(r: &mut R, k: &str) -> Found {
    let ki = r.kix(k);
    let all = !r.rd(NK::Inh(INH_ALL)).is_empty() || ki.is_some_and(|ki| !r.rd(NK::Inh(ki | INH_ACC_BIT)).is_empty());
    let written = ki.is_some_and(|ki| !r.rd(NK::Inh(ki)).is_empty()) || (num_text(k) && !r.rd(NK::Inh(INH_NUM)).is_empty());
    let val = if all || written || OBJ_PROTO_KEYS.contains(&k) { AV::top() } else { AV::prim(P_UNDEF) };
    let objb = !all && !written && OBJ_PROTO_KEYS.contains(&k);
    Found { val, unk: all || k == "__proto__", objb, ..Found::default() }
}

/// Object.prototype may hold accessors / read-only keys the program defined (`INH_ALL`).
fn objproto_acc<R: Rd>(r: &mut R) -> bool {
    !r.rd(NK::Inh(INH_ALL)).is_empty() || !r.rd(NK::Inh(INH_ACC)).is_empty()
}

/// [[Get]] of k on a prototype site: its own key (the class body defines it: no fall-through) or further up.
fn proto_get<R: Rd>(r: &mut R, p: u32, k: &str, depth: u32) -> Found {
    if is_accessor(r, p, k) {
        return accessor_get(r, p, k);
    }
    let val = field(r, p, k);
    // (an escaped prototype may hold a getter unknown code defined: `fsite_get`)
    let mut v = Found { unk: val.top && r.escaped(p), val, ..Found::default() };
    if !r.tab().proto_keys.get(&p).is_some_and(|ks| ks.contains(k)) {
        let up = chain(r, p, k, depth);
        v.join(&up);
    }
    v
}

/// [[Get]] of accessor k own on prototype site p: its getter, or undefined without one.
fn accessor_get<R: Rd>(r: &mut R, p: u32, k: &str) -> Found {
    let getters = field(r, p, &acc_key(true, k));
    let has_getter = r.tab().getter_keys.get(&p).is_some_and(|ks| ks.contains(k));
    Found { getters, val: if has_getter { AV::default() } else { AV::prim(P_UNDEF) }, unk: false, objb: false }
}

/// The setters a [[Set]] of k on site s (instance or prototype) runs instead of creating an own property; None: a data
/// property (or none) is found first.
fn chain_setters<R: Rd>(r: &mut R, s: u32, k: &str, depth: u32) -> Option<AV> {
    if r.tab().proto_class.contains_key(&s) && is_accessor(r, s, k) {
        return Some(field(r, s, &acc_key(false, k)));
    }
    if r.tab().proto_class.contains_key(&s) && r.tab().proto_keys.get(&s).is_some_and(|ks| ks.contains(k)) {
        return None;
    }
    if depth > MAX_DEPTH {
        return Some(AV::top());
    }
    let (protos, objp) = protos(r, s);
    if protos.top {
        return Some(AV::top());
    }
    if objp && objproto_acc(r) {
        return Some(AV::top()); // Object.prototype: maybe a setter / read-only key the program defined
    }
    let mut out: Option<AV> = None;
    for &p in &protos.objs {
        // (a constructor function's prototype / instance site: no accessor unless unknown code defined one)
        let fs = is_fsite(r.tab(), p);
        if r.literal_keys(p).is_some() {
            // an object literal: no accessor of its own unless unknown code defined one; above it Object.prototype
            if r.escaped(p) || objproto_acc(r) {
                return Some(AV::top());
            }
            continue;
        }
        if !r.tab().proto_class.contains_key(&p) && !fs || fs && r.escaped(p) {
            return Some(AV::top());
        }
        if let Some(x) = chain_setters(r, p, k, depth + 1) {
            out.get_or_insert_with(AV::default).join(&x);
        }
    }
    out
}

/// Keys every instance of class site c has from the end of its construction's init prefixes on (see `init_of`).
fn own_certain<R: Rd>(r: &mut R, c: u32, depth: u32) -> Vec<String> {
    let Some(&(ct, _)) = r.tab().class.get(&c) else { return Vec::new() };
    let Some(init) = r.tab().init.get(&ct).cloned() else { return Vec::new() };
    if !init.derived {
        return init.keys;
    }
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let parents = r.rd(NK::Meta(c, PARENT));
    if parents.top || parents.prim & !P_UNDEF != 0 || parents.objs.is_empty() || !parents.objs.iter().all(|p| r.tab().class.contains_key(p)) {
        return Vec::new();
    }
    let mut base: Option<Vec<String>> = None;
    let mut closed = true;
    for &p in &parents.objs {
        let ks = own_certain(r, p, depth + 1);
        closed &= chain_closed(r, p, depth + 1);
        base = Some(match base {
            None => ks,
            Some(b) => b.into_iter().filter(|k| ks.contains(k)).collect(),
        });
    }
    let mut ks = base.unwrap_or_default();
    // the derived prefix's keys are certain only when no base constructor can observe `this` (a virtual call from the base
    // constructor would read them before they exist)
    if closed {
        for k in init.keys {
            if !ks.contains(&k) {
                ks.push(k);
            }
        }
    }
    ks
}

fn chain_closed<R: Rd>(r: &mut R, c: u32, depth: u32) -> bool {
    let Some(&(ct, _)) = r.tab().class.get(&c) else { return false };
    let Some(init) = r.tab().init.get(&ct).cloned() else { return false };
    if !init.closed {
        return false;
    }
    if !init.derived {
        return true;
    }
    if depth > MAX_DEPTH {
        return false;
    }
    let parents = r.rd(NK::Meta(c, PARENT));
    !parents.top && parents.prim & !P_UNDEF == 0 && !parents.objs.is_empty() && parents.objs.iter().all(|&p| chain_closed(r, p, depth + 1))
}

/// `inst_certain` for the read-only parameter rule (predict_ro.rs `ro_inst`)
/// The [[Prototype]]s of object site `s` (`protos`: Top when unknown; the bool: maybe Object.prototype), and whether `s`
/// is a constructor function's prototype / instance site or an object literal (no accessor of its own unless it escaped).
pub(super) fn plain_protos(g: &mut G, s: u32) -> Option<(AV, bool)> {
    if !(is_fsite(&g.cls, s) || literal_keys_of(g, s).is_some()) {
        return None;
    }
    Some(protos(g, s))
}
pub(super) fn certain_keys(g: &mut G, s: u32) -> Vec<String> {
    inst_certain(g, s)
}

/// Keys certainly own on instance site s (the intersection over its classes).
fn inst_certain<R: Rd>(r: &mut R, s: u32) -> Vec<String> {
    let protos = r.rd(NK::Meta(s, PROTO));
    if protos.top || protos.objs.is_empty() {
        return Vec::new();
    }
    let mut out: Option<Vec<String>> = None;
    for &p in &protos.objs {
        let Some(&c) = r.tab().proto_class.get(&p) else { return Vec::new() };
        let ks = own_certain(r, c, 0);
        out = Some(match out {
            None => ks,
            Some(o) => o.into_iter().filter(|k| ks.contains(k)).collect(),
        });
    }
    out.unwrap_or_default()
}

/// [[Get]] of k on a prototype or instance site, before calling getters (None: not one of those).
fn lookup<R: Rd>(r: &mut R, s: u32, k: &str) -> Option<Found> {
    if r.tab().proto_class.contains_key(&s) {
        return Some(proto_get(r, s, k, 0));
    }
    if r.tab().inst.contains(&s) {
        let mut v = Found { val: field(r, s, k), ..Found::default() };
        if !inst_certain(r, s).iter().any(|x| x == k) {
            let up = chain(r, s, k, 0);
            v.join(&up);
        }
        return Some(v);
    }
    if is_fsite(r.tab(), s) {
        return Some(fsite_get(r, s, k, 0));
    }
    None
}

/// predict.rs `get_site` hook: [[Get]] of k on a class, prototype or instance site (None: not one of those).
pub(super) fn get_site(g: &mut G, s: u32, k: &str) -> Option<AV> {
    if g.cls.class.contains_key(&s) {
        // `prototype` is non-writable and non-configurable: the prototype site; other members as for functions
        return (k == "prototype").then(|| field(g, s, k));
    }
    if g.cls.fctor.contains_key(&s) {
        // a constructor function's `prototype`: its prototype site and what the program stored there; other members as
        // for functions
        return (k == "prototype").then(|| field(g, s, k));
    }
    if g.cls.ta_elems.contains_key(&s) && k.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | 'I' | 'N')) {
        return Some(AV::top()); // maybe an element (predict_ta.rs)
    }
    if g.opts.seal {
        let is_ta = g.cls.ta_elems.contains_key(&s);
        let is_dv = g.cls.dv_sites.contains(&s);
        // The prototype may acquire an arbitrary getter via user code.
        // Assume neither a numeric result nor an effect-free access.
        if is_ta && k == "length" && !g.read(NK::Inh(INH_TA_PROTO)).is_empty() {
            g.escape(&AV::site(s));
            return Some(AV::top());
        }
        let fast_val = if (is_ta && matches!(k, "length" | "byteLength" | "byteOffset"))
            || (is_dv && matches!(k, "byteLength" | "byteOffset"))
        {
            Some(AV::num(Range::U32))
        } else if is_ta && k == "BYTES_PER_ELEMENT" {
            Some(AV::num(Range::new(1.0, 8.0)))
        } else if (is_ta || is_dv) && matches!(k, "buffer" | "constructor") {
            Some(AV::top())
        } else if (is_dv && natives::DV_GET.iter().any(|d| d.0 == k))
            || (is_ta && matches!(k, "subarray" | "slice" | "fill" | "copyWithin" | "set" | "indexOf" | "lastIndexOf" | "includes"))
        {
            Some(AV::top())
        } else {
            None
        };
        let is_ro_prop = (is_ta && matches!(k, "length" | "byteLength" | "byteOffset" | "buffer" | "BYTES_PER_ELEMENT"))
            || (is_dv && matches!(k, "byteLength" | "byteOffset" | "buffer"));
        if let Some(rv) = fast_val {
            let ki = g.key(k);
            // Getter-only accessors (length/byteLength/byteOffset/buffer) and non-writable BYTES_PER_ELEMENT
            // cannot be shadowed by [[Set]] even on escaped instances; only defineProperty/setPrototypeOf could (INH_DEF_TA).
            let esc_ok = !g.esc[s as usize]
                || (is_ro_prop && g.read(NK::Inh(INH_DEF_TA)).is_empty() && g.read(NK::Inh(ki | INH_DEF_BIT)).is_empty() && g.read(NK::Inh(INH_LEAK)).is_empty())
                || (!is_ro_prop
                    && g.read(NK::Inh(INH_DEF_TA)).is_empty()
                    && g.read(NK::Inh(ki | INH_DEF_BIT)).is_empty()
                    && g.read(NK::Inh(INH_LEAK)).is_empty()
                    && g.read(NK::Inh(ki | INH_TW_BIT)).is_empty()
                    && g.read(NK::Inh(INH_TW_OBJ)).is_empty());
            if esc_ok
                && g.read(NK::Inh(INH_ALL)).is_empty()
                && g.read_raw(NK::Field(s, ki)).is_empty()
                && (is_ro_prop || g.read_raw(NK::Dyn(s)).primitive())
                && g.read(NK::Inh(ki)).is_empty()
                && g.read(NK::Inh(ki | INH_G_BIT)).is_empty()
                && g.read(NK::Inh(ki | INH_ACC_BIT)).is_empty()
            {
                return Some(rv);
            }
        }
    }
    let f = lookup(g, s, k)?;
    let mut v = f.val;
    if f.unk {
        g.escape(&AV::site(s)); // unknown code (an unmodeled getter, `__proto__`) may receive the object
    }
    if !f.getters.is_empty() {
        let x = g.call_value(&f.getters, &[], &AV::site(s));
        v.join(&x);
    }
    Some(v)
}

/// Read-only check for `func_pred`: every receiver in `a` is a proven TypedArray (never null/undefined/primitive)
/// whose `%TypedArray%.prototype.length` getter cannot have been shadowed or replaced.
pub(super) fn ta_len_intact(g: &G, a: &AV) -> bool {
    if !g.opts.seal || a.top || a.prim != 0 || a.objs.is_empty() {
        return false;
    }
    let emp = |nk: NK| g.nid.get(&nk).is_none_or(|&n| g.nodes[n as usize].is_empty());
    if !emp(NK::Inh(INH_TA_PROTO)) { return false; }
    let ki = match g.key_ix.get("length") {
        Some(&ki) => ki,
        None => {
            return a.objs.iter().all(|s| g.cls.ta_elems.contains_key(s))
                && emp(NK::Inh(INH_ALL))
                && (a.objs.iter().all(|&s| !g.esc[s as usize]) || (emp(NK::Inh(INH_DEF_TA)) && emp(NK::Inh(INH_LEAK))));
        }
    };
    if !emp(NK::Inh(INH_ALL)) || !emp(NK::Inh(ki)) || !emp(NK::Inh(ki | INH_G_BIT)) || !emp(NK::Inh(ki | INH_ACC_BIT)) {
        return false;
    }
    let def_ok = emp(NK::Inh(INH_DEF_TA)) && emp(NK::Inh(ki | INH_DEF_BIT)) && emp(NK::Inh(INH_LEAK));
    a.objs.iter().all(|&s| g.cls.ta_elems.contains_key(&s) && emp(NK::Field(s, ki)) && (!g.esc[s as usize] || def_ok))
}

/// predict.rs `set` hook: [[Set]] of k on a prototype or instance site that reaches a setter (true: handled — the setters
/// were called with the receiver and the value; no own property is created).
pub(super) fn set_site(g: &mut G, s: u32, k: &str, v: &AV) -> bool {
    if !g.cls.proto_class.contains_key(&s) && !g.cls.inst.contains(&s) && !is_fsite(&g.cls, s) {
        return false;
    }
    if g.cls.inst.contains(&s) && inst_certain(g, s).iter().any(|x| x == k) {
        return false;
    }
    let start = s;
    match chain_setters(g, start, k, 0) {
        None => false,
        Some(setters) => {
            // a data property may still be found on another path: the own write happens too
            let x = g.call_value(&setters, std::slice::from_ref(v), &AV::site(s));
            let _ = x;
            false
        }
    }
}

/// predict.rs `call_method` hook: the inherited member called as `o.k(...)` on a class / prototype / instance site, beyond
/// its own field (which the caller has already called). None: not such a site, or the member is not modeled.
/// k is a static data member of class site s, defined by the class body
pub(super) fn is_static_member(g: &G, s: u32, k: &str) -> bool {
    g.cls.static_keys.get(&s).is_some_and(|ks| ks.contains(k)) && !g.cls.accessor_keys.get(&s).is_some_and(|ks| ks.contains(k))
}
pub(super) fn inherited(g: &mut G, s: u32, k: &str) -> Option<AV> {
    if g.cls.class.contains_key(&s) {
        // a static member of the class body; inherited statics / Function.prototype: not modeled
        let st = g.cls.static_keys.get(&s).is_some_and(|ks| ks.contains(k)) && !is_accessor(g, s, k);
        return st.then(AV::default);
    }
    let own_done = if g.cls.proto_class.contains_key(&s) {
        g.cls.proto_keys.get(&s).is_some_and(|ks| ks.contains(k)) && !is_accessor(g, s, k)
    } else if g.cls.inst.contains(&s) {
        inst_certain(g, s).iter().any(|x| x == k)
    } else if is_fsite(&g.cls, s) {
        false
    } else {
        return None;
    };
    if own_done {
        return Some(AV::default()); // the own field, already called
    }
    let f = if g.cls.proto_class.contains_key(&s) && is_accessor(g, s, k) {
        accessor_get(g, s, k)
    } else {
        chain(g, s, k, 0)
    };
    let mut m = f.val;
    if f.unk {
        g.escape(&AV::site(s));
    }
    if !f.getters.is_empty() {
        let x = g.call_value(&f.getters, &[], &AV::site(s));
        m.join(&x);
    }
    Some(m)
}

/// A call of `s.k(...)` where the lookup may end at Object.prototype's own built-in k (`toString` of a constructor
/// function's instance whose prototype assigns its own): the program's methods it may find, with Top only from that
/// built-in (None: not such a lookup, or Top from elsewhere). The caller adds what the built-in gives (`objproto_native`).
pub(super) fn inherited_call(g: &mut G, s: u32, k: &str) -> Option<AV> {
    if !g.cls.inst.contains(&s) && !is_fsite(&g.cls, s) || g.cls.class.contains_key(&s) || g.cls.proto_class.contains_key(&s) {
        return None;
    }
    if g.cls.inst.contains(&s) && inst_certain(g, s).iter().any(|x| x == k) || is_fsite(&g.cls, s) && fsite_certain(g, s, k) {
        return None;
    }
    let f = chain(g, s, k, 0);
    if f.unk || !f.objb || !f.getters.is_empty() {
        return None;
    }
    Some(AV { top: false, ..f.val })
}

/// After the solve: the value of method k on every receiver site of `a` (instance sites that never escaped, no own k),
/// for a direct-call prediction. None: not all receivers are such instances.
pub(super) fn method_value(g: &G, a: &AV, k: &str) -> Option<AV> {
    if a.top || a.prim != 0 || a.objs.is_empty() || !a.objs.iter().all(|s| g.cls.inst.contains(s) && !g.esc[*s as usize]) {
        return None;
    }
    let mut r = Peek(g);
    let mut v = AV::default();
    for &s in &a.objs {
        let own = field(&mut r, s, k);
        if !own.is_empty() || inst_certain(&mut r, s).iter().any(|x| x == k) {
            return None; // an own property (a function-valued field): not this prediction
        }
        let m = chain(&mut r, s, k, 0);
        if !m.getters.is_empty() {
            return None;
        }
        v.join(&m.val);
    }
    Some(v)
}

/// Ignore escape only for guesses. A consumer must verify the prediction at run time
/// before using it, or use it for heat alone.
struct Raw<'a, 'b>(&'a G<'b>);
impl Rd for Raw<'_, '_> {
    fn rd(&mut self, k: NK) -> AV {
        self.0.nid.get(&k).map(|&n| self.0.nodes[n as usize].clone()).unwrap_or_default()
    }
    fn kix(&mut self, k: &str) -> Option<u32> {
        self.0.key_ix.get(k).copied()
    }
    fn tab(&self) -> &Tab {
        &self.0.cls
    }
    fn escaped(&self, _: u32) -> bool {
        false
    }
    fn literal_keys(&self, s: u32) -> Option<Vec<String>> {
        literal_keys_of(self.0, s)
    }
}

/// Heat only (predict_hot.rs `loop_callees`; nothing but speed depends on it): the functions method k of the receiver sites
/// `a` may be — own fields, then the [[Prototype]] chain — when every site is a class instance, escaped or not (unknown code
/// could give an escaped one another method: then the guess is only wrong about speed). None: a site that is not an
/// instance, a getter on the way, a chain the solve does not model.
pub(super) fn method_guess(g: &G, a: &AV, k: &str) -> Option<AV> {
    if a.top || a.objs.is_empty() || !a.objs.iter().all(|s| g.cls.inst.contains(s)) {
        return None;
    }
    let mut r = Raw(g);
    let mut v = AV::default();
    for &s in &a.objs {
        let own = field(&mut r, s, k);
        v.join(&own);
        if inst_certain(&mut r, s).iter().any(|x| x == k) {
            continue;
        }
        let m = chain(&mut r, s, k, 0);
        if !m.getters.is_empty() || m.val.top {
            return None;
        }
        v.join(&m.val);
    }
    Some(v)
}

/// Guess only. Even a known getter can be replaced without changing the prototype epoch.
pub(super) fn getter_guess(g: &G, a: &AV, k: &str) -> Option<AV> {
    if a.top || a.prim != 0 || a.objs.is_empty() || matches!(k, "length" | "byteLength" | "byteOffset") {
        return None;
    }
    let mut r = Raw(g);
    let mut v = AV::default();
    for &s in &a.objs {
        if !g.cls.inst.contains(&s) {
            return None;
        }
        let m = lookup(&mut r, s, k)?;
        if m.getters.is_empty() {
            return None;
        }
        v.join(&m.getters);
    }
    Some(v)
}

/// A single ordinary read, no captures, handlers or other effects. The generated
/// fast path requires a number, so it can also subsume the release field check.
pub(super) fn getter_field(f: &mir::Func) -> Option<&str> {
    if f.kind != FnKind::Method || f.nparams != 0 || f.ncaptures != 0 || f.rest || is_gen(f) {
        return None;
    }
    let [b] = f.blocks.as_slice() else { return None };
    let [recv, read, tail @ ..] = b.insts.as_slice() else { return None };
    let Op::GetProp(o, k) = &read.op else { return None };
    let ret = match tail {
        [] => read.dst,
        [check] if matches!(&check.op, Op::TypeChk(v, c) if *v == read.dst && c.tf == P_NUM
            && c.kind == crate::types::Kind::Field && c.mode == crate::types::Mode::On)
            && !matches!(check.exc, mir::Exc::To(..)) => check.dst,
        _ => return None,
    };
    (matches!(recv.op, Op::This) && *o == recv.dst && matches!(b.term, Term::Return(v) if v == ret)
        && !matches!(read.exc, mir::Exc::To(..)) && !is_index_key(k)).then_some(k)
}

#[test]
fn simple_getter_body() {
    use crate::types::{Kind, Mode, TChk};
    let inst = |dst, op| mir::Inst { dst, op, hint: crate::hir::HTy::Other, exc: mir::Exc::Ret, src: 0 };
    let mut f = mir::Func {
        id: DeclId(7), name: String::new(), nparams: 0, tys: vec![MTy::V; 3], is_init: false,
        kind: FnKind::Method, rest: false, inst_hint: 0, length: 0, ncaptures: 0,
        gk: crate::hir::GenKind::None, locs: vec![],
        blocks: vec![mir::Block {
            params: vec![], term: Term::Return(1),
            insts: vec![inst(0, Op::This), inst(1, Op::GetProp(0, "data".into()))],
        }],
    };
    assert_eq!(getter_field(&f), Some("data"));
    f.ncaptures = 1;
    assert_eq!(getter_field(&f), None);
    f.ncaptures = 0;
    f.blocks[0].term = Term::Return(2);
    for (mode, tf, accept) in [(Mode::On, P_NUM, true), (Mode::On, P_STR, false), (Mode::Report, P_NUM, false), (Mode::Debug, P_NUM, false)] {
        let c = TChk { tf, kind: Kind::Field, mode, known: false, off: 0, at: String::new(), desc: String::new(), exp: String::new(), field: Some((1, "data".into())) };
        f.blocks[0].insts.push(inst(2, Op::TypeChk(1, Box::new(c))));
        assert_eq!(getter_field(&f).is_some(), accept);
        f.blocks[0].insts.pop();
    }
    f.blocks[0].insts.push(inst(2, Op::SetProp(0, "data".into(), 1)));
    assert_eq!(getter_field(&f), None);
}

/// IPred::ProtoICP: every object receiver of `a` is a constructor function's instance / prototype site that never escaped,
/// with no own value of k the solve saw (the [[Get]] probably finds k on a prototype). A guess for the cache's inline test
/// only: any receiver is still looked up.
pub(super) fn proto_held(g: &G, a: &AV, k: &str) -> bool {
    if a.top || a.objs.is_empty() {
        return false;
    }
    let mut r = Peek(g);
    a.objs.iter().all(|&s| is_fsite(&g.cls, s) && !g.esc[s as usize] && field(&mut r, s, k).is_empty())
}

/// IPred::NewInst for a `new C(...)` (not `super(...)`) after the solve: the callee is exactly one class site of a base
/// class (no `extends`) whose constructor hands new.target to nobody and never returns another object, and whose class
/// and prototype sites never escaped (no unknown code could add an accessor that a `this.k = v` of the init prefix would
/// run). The result: the constructor function and its init-prefix keys (added in order before anything can observe the
/// instance, so allocating the instance with them already in place is not observable).
pub(super) fn new_inst(g: &G, fv: &AV) -> Option<(u32, Vec<String>)> {
    new_inst_esc(g, fv, false)
}

/// `new_inst` for a class or prototype site that escaped (IPred::NewInstG): unknown code may have added an accessor or a
/// read-only key to a prototype of the chain, so the runtime decides (rt/tsn2_opt.h tsn2p_new_inst_g): the cached class
/// serves while tsn2_proto_epoch is the one at which no object of the chain had any of the keys (each a PROTO-class plain
/// object); otherwise the instance is the generic construct's (no key in place, the constructor's stores add them). No slot
/// kinds, no stack allocation, no InstSlot (those trust facts about every instance of the class). Only for a `new` in a loop
/// (predict.rs: loop depth > 0): every escaped-class `new` of pi was +310 KB of .text, those in loops +15 KB.
pub(super) fn new_inst_g(g: &G, fv: &AV) -> Option<(u32, Vec<String>)> {
    if new_inst(g, fv).is_some() {
        return None;
    }
    new_inst_esc(g, fv, true)
}

fn new_inst_esc(g: &G, fv: &AV, esc_ok: bool) -> Option<(u32, Vec<String>)> {
    // (undefined: the class binding read before its initialization; LIR tests the callee and leaves a non-object to the
    // generic construct, which throws)
    if fv.top || fv.prim & !P_UNDEF != 0 || fv.objs.len() != 1 {
        return None;
    }
    let c = fv.objs[0];
    let &(ct, p) = g.cls.class.get(&c)?;
    let init = g.cls.init.get(&ct)?;
    // (a rest parameter: the direct entry has no rest array, only [[Construct]] collects the arguments)
    if init.derived || !init.nt_ok || (!esc_ok && (g.esc[c as usize] || g.esc[p as usize] || g.integ.contains(&p))) || g.funcs[ct as usize].rest {
        return None;
    }
    let inst = *g.cls.inst_of.get(&c)?;
    // a constructor that may return an object other than its own instance replaces the instance
    let r = Peek(g).rd(NK::Ret(ct));
    if r.top || r.objs.iter().any(|&o| o != inst) {
        return None;
    }
    let acc = g.cls.accessor_keys.get(&p);
    if init.keys.iter().any(|k| k == "__proto__" || acc.is_some_and(|a| a.contains(k))) {
        return None;
    }
    // (a setter / read-only key on Object.prototype would take a `this.k = v` of the init prefix)
    if !esc_ok && objproto_acc(&mut Peek(g)) {
        return None;
    }
    // (a private name is a value: the constructor adds it and what comes after it)
    Some((ct, init.keys.iter().take_while(|k| !is_priv(k)).cloned().collect()))
}

/// IPred::InstSlot for a [[Get]] / [[Set]] / DefineField of `k` on `o`: `o` is only ever instances of one base class whose
/// construction NewInst allocates (`new_inst`) and whose whole constructor is its init prefix (so a finished instance has
/// exactly the init keys: the class NewInst caches) and `k` is one of them. LIR guards on that hidden class, so this only
/// decides where the guard is worth emitting. The result: the constructor function and the slot of `k`.
/// The third result: the slot is a proof (proof rule (a), `inst_keys_proven`), no hidden-class test needed. A proven slot
/// may serve several instance sites (a base class and its subclasses: the base keys come first in every one of them).
/// Never inside a class constructor (`fi`): the proof holds from the end of construction on, and a constructor runs on
/// instances that the generic construct allocated without keys (the init prefix adds them).
/// A write (`write`) is no proof on an instance site that may be frozen, sealed or made non-extensible (`G::integ`): its
/// keys stay where they are, but a write of them may throw.
fn fslot_why() -> Option<&'static str> {
    static W: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    W.get_or_init(|| std::env::var("TSN_V2_FSLOT_WHY").ok()).as_deref()
}

pub(super) fn inst_slot(g: &G, fi: u32, o: &AV, k: &str, write: bool) -> Option<(u32, u32, bool)> {
    if fslot_why() == Some(k) {
        eprintln!("fslot-q: .{k} in {} top={} prim={} objs={:?} finst={:?}", g.funcs[fi as usize].name, o.top, o.prim, o.objs, o.objs.iter().map(|s| g.cls.finst.contains_key(s)).collect::<Vec<_>>());
    }
    if !o.top && o.prim == 0 && !o.objs.is_empty() && o.objs.iter().all(|s| g.cls.finst.contains_key(s)) {
        return finst_slot(g, fi, o, k, write);
    }
    if o.top || o.prim != 0 || o.objs.is_empty() || !o.objs.iter().all(|s| g.cls.inst.contains(s)) {
        return None;
    }
    let class_of = |s: u32| g.cls.class_of_inst.get(&s).copied();
    if g.opts.proofs && !g.cls.init.contains_key(&fi) {
        let mut slot: Option<u32> = None;
        let all = o.objs.iter().all(|&s| match inst_keys_proven(g, s).filter(|_| !(write && g.integ.contains(&s))).and_then(|keys| keys.iter().position(|x| x == k)) {
            Some(i) if slot.is_none_or(|x| x == i as u32) => {
                slot = Some(i as u32);
                true
            }
            _ => false,
        });
        if all
            && let Some(slot) = slot
            && let Some(c) = class_of(o.objs[0])
        {
            return Some((g.cls.class[&c].0, slot, true));
        }
    }
    if o.objs.len() != 1 {
        return None;
    }
    let s = o.objs[0];
    let c = class_of(s)?;
    let (ct, keys) = new_inst(g, &AV::site(c))?;
    if !g.cls.init.get(&ct).is_some_and(|i| i.closed && i.keys.len() == keys.len()) || keys.len() > 32 {
        return None;
    }
    let slot = keys.iter().position(|x| x == k)? as u32;
    Some((ct, slot, false))
}

/// `inst_slot` on instances of constructor functions (`new F`, F a function of the program): proven slots only
/// (`finst_keys_proven`; there is no cached instance class to test), the same slot in every site of `o`.
fn finst_slot(g: &G, fi: u32, o: &AV, k: &str, write: bool) -> Option<(u32, u32, bool)> {
    if !g.opts.proofs || super::off_by("fslot") {
        return None;
    }
    let mut out: Option<(u32, u32)> = None;
    for &s in &o.objs {
        let (f, keys) = finst_keys_proven(g, s)?;
        // (inside the constructor or one of its init helpers the instance is still being built; a frozen / sealed one refuses writes)
        if f == fi || g.cls.finit_helpers.contains(&(f, fi)) || (write && g.integ.contains(&s)) {
            return None;
        }
        let i = keys.iter().position(|x| x == k)? as u32;
        match out {
            None => out = Some((f, i)),
            Some((_, j)) if j == i => {}
            _ => return None,
        }
    }
    out.map(|(f, i)| (f, i, true))
}

/// Proof rule (a) for an instance site `s` of a constructor function F (`Tab::finst`): every object of `s` has F's init
/// prefix keys (`Tab::finit`, in order) at inline slots 0..n-1 as own writable data properties for its whole life. Like
/// `inst_keys_proven` for classes:
///   - `new F` allocates by OrdinaryCreate, whose class has clamp(F's inst_hint, 4, 64) inline slots (rt/tsn2_class.h
///     tsn2_inst_cap) — at least n — and the prefix adds the keys in order before anything can see the object; each store
///     creates an own data property: the only prototype is F's own prototype site (`F.prototype` never assigned), which,
///     like F and `s`, never escaped (no accessor or read-only key can be on it), is not frozen, and Object.prototype has no
///     accessor the program defined (`objproto_acc`); no key is `__proto__`;
///   - nothing changes them later: `s` never escaped, no computed-key write reaches it (Elem / Dyn empty), and F returns no
///     other object (which `new F` would give instead).
/// The result: F and the keys.
fn finst_keys_proven(g: &G, s: u32) -> Option<(u32, Vec<String>)> {
    let r = finst_keys_proven_(g, s);
    if let Err(why) = &r
        && fslot_why().is_some()
    {
        let f = g.cls.finst.get(&s).and_then(|c| g.cls.fctor.get(c)).map(|x| g.funcs[x.0 as usize].name.clone()).unwrap_or_default();
        eprintln!("fslot: s{s} ({f}): {why}");
    }
    r.ok()
}
fn finst_keys_proven_(g: &G, s: u32) -> Result<(u32, Vec<String>), &'static str> {
    if g.esc[s as usize] {
        return Err("instance escaped");
    }
    let &c = g.cls.finst.get(&s).ok_or("no ctor")?;
    let &(f, p, inst) = g.cls.fctor.get(&c).ok_or("no fctor")?;
    if inst != s || g.esc[c as usize] || g.esc[p as usize] || g.integ.contains(&p) {
        return Err("ctor / prototype escaped or frozen");
    }
    let mut r = Peek(g);
    let pv = field(&mut r, c, "prototype");
    if pv.top || pv.prim != 0 || pv.objs != [p] || objproto_acc(&mut r) {
        return Err("prototype not its own / Object.prototype accessor");
    }
    if !finit_ok(&mut r, c, f) {
        return Err("finit guards");
    }
    let cap = fctor_cap(g, f).unwrap_or(g.funcs[f as usize].inst_hint).clamp(4, 64) as usize;
    let mut keys = g.cls.finit.get(&f).ok_or("no init")?.clone();
    if keys.is_empty() || keys.iter().any(|k| k == "__proto__" || is_priv(k)) || keys.len() > cap {
        return Err("keys");
    }
    let ret = r.rd(NK::Ret(f));
    if ret.top || ret.objs.iter().any(|&o| o != s) {
        return Err("returns another object");
    }
    let filled = |k: NK| g.nid.get(&k).is_some_and(|&n| !g.nodes[n as usize].is_empty());
    if filled(NK::Elem(s)) || filled(NK::Dyn(s)) {
        return Err("computed-key writes");
    }
    // (if extra keys added later can push nkeys > cap, slot cap-1 holds the overflow pointer and key cap-1 moves to ovf[0];
    // slots 0..cap-2 stay inline for the object's life)
    let extra = g.key_ix.iter().filter(|(k, ki)| !keys.iter().any(|x| x == *k) && filled(NK::Field(s, **ki))).count();
    if keys.len() + extra > cap {
        keys.truncate(cap - 1);
    }
    // (each prefix store made an own property: no setter on the chain took it)
    if !keys.iter().all(|k| fsite_certain(&mut r, s, k)) {
        return Err("a prefix store may meet a setter");
    }
    Ok((f, keys))
}

/// Proof rule (a) (REPORT-v2opt round 5, docs/design-v2-ir.md §3.5): the keys every object of instance site `s` has, in
/// this order, at inline slots 0..n-1, as own writable data properties, for its whole life. None: not proven.
///   - it has them once constructed (callers: never inside a constructor): every constructor of the class chain is closed (`chain_closed`: nothing observes the instance
///     before the keys of `own_certain` are added, base keys first, in this order), whichever way the instance is allocated
///     (NewInst, or the generic construct: OrdinaryCreate + one addkey per key) as long as it gets at least n inline slots
///     (OrdinaryCreate: clamp(sum of inst_hint over the class chain, 4, 64); NewInst: n). A `this.k = v` of a prefix creates an
///     own data property: no class prototype of the chain has an accessor `k`, Object.prototype has no accessor or read-only
///     key the program defined (`objproto_acc`), no key is `__proto__`;
///   - nothing changes them later: `s` never escaped, so every operation that reaches its objects is one the solve models;
///     of those only [[Set]] / DefineField of a key (`set`: it flows into `Field(s, k)`) and computed-key writes (`Elem(s)` /
///     `Dyn(s)`) add keys, and none of them reaches `s` with a key outside the list. Deleting, freezing, defineProperty,
///     setPrototypeOf, `__proto__` writes (a key outside the list), Object.assign / spread into it and Reflect.* are
///     unmodeled (escape) or such writes; Object.freeze / seal / preventExtensions keep the keys, their slots and their
///     values (they only change attributes and the hidden class): the site stays, marked `G::integ` (writes are no proof);
///   - the class, prototype and parent sites never escaped (nothing unseen can add an accessor to a prototype of the chain
///     or construct the class with another new.target), every constructor hands new.target only to super() and returns no
///     other object (otherwise the construct bails, which makes the class site escape).
pub(super) fn inst_keys_proven(g: &G, s: u32) -> Option<Vec<String>> {
    if !g.opts.proofs || g.esc[s as usize] {
        return None;
    }
    let c0 = *g.cls.class_of_inst.get(&s)?;
    let mut r = Peek(g);
    if !chain_closed(&mut r, c0, 0) || objproto_acc(&mut r) {
        return None;
    }
    let keys = own_certain(&mut r, c0, 0);
    if keys.iter().any(|k| k == "__proto__") {
        return None;
    }
    let mut inst_cap = 0; // rt/tsn2_class.h tsn2_inst_cap
    let mut c = c0;
    let mut base_reached = false;
    for _ in 0..=MAX_DEPTH {
        let &(ct, p) = g.cls.class.get(&c)?;
        let init = g.cls.init.get(&ct)?;
        inst_cap += g.funcs[ct as usize].inst_hint;
        // (a frozen prototype's read-only keys would make a `this.k = v` of the init prefix throw: as if escaped)
        if g.esc[c as usize] || g.esc[p as usize] || g.integ.contains(&p) || !init.nt_ok {
            return None;
        }
        // (several evaluations of a class: one instance site, but different private names)
        if !g.cls.once.contains(&c) && init.keys.iter().any(|k| is_priv(k)) {
            return None;
        }
        let ret = r.rd(NK::Ret(ct));
        if ret.top || ret.objs.iter().any(|o| !g.cls.inst.contains(o)) {
            return None;
        }
        if g.cls.accessor_keys.get(&p).is_some_and(|a| keys.iter().any(|k| a.contains(k))) {
            return None;
        }
        if !init.derived {
            base_reached = true;
            break;
        }
        let parents = r.rd(NK::Meta(c, PARENT));
        if parents.top || parents.prim != 0 || parents.objs.len() != 1 {
            return None;
        }
        c = parents.objs[0];
        if !g.cls.class.contains_key(&c) {
            return None;
        }
    }
    let filled = |k: NK| g.nid.get(&k).is_some_and(|&n| !g.nodes[n as usize].is_empty());
    if !base_reached || keys.len() > inst_cap.clamp(4, 64) as usize || filled(NK::Elem(s)) || filled(NK::Dyn(s)) {
        return None;
    }
    if !g.key_ix.iter().all(|(k, &ki)| keys.iter().any(|x| x == k) || !filled(NK::Field(s, ki))) {
        return None;
    }
    Some(keys)
}

/// Does predict.rs `transfer` dispatch this instruction here?
pub(super) fn handles(i: &mir::Inst) -> bool {
    match &i.op {
        Op::Construct(..) => true,
        Op::Class(op, _) => matches!(
            op,
            ClassOp::MakeClass { .. }
                | ClassOp::DefineMethod { .. }
                | ClassOp::DefineField
                | ClassOp::GetProto
                | ClassOp::BindThis
                | ClassOp::CheckThis
                | ClassOp::DerivedResult
                | ClassOp::GetSuper
                | ClassOp::Hole
                | ClassOp::PrivGet(_)
                | ClassOp::PrivSet(_)
                | ClassOp::PrivAdd { .. }
                | ClassOp::PrivAddAccessor(_)
                | ClassOp::PrivHas
        ),
        _ => false,
    }
}

fn generic(g: &mut G, avs: &[AV]) -> AV {
    for a in avs {
        g.escape(a);
    }
    if let Some((t, rest)) = avs.split_first() {
        g.unknown_call(t, rest, None);
    }
    AV::top()
}

/// `new Array(...)` with the built-in Array (its global binding read by name and kept, `global_fixed`): an array site of
/// its own (predict.rs `site_kind`). One number argument is a length (holes, or a RangeError); otherwise the arguments
/// are the elements. Runs no user code. The binding's fact is read while the solve runs: should it stop holding, the
/// next evaluation takes the generic path and the site escapes.
fn new_array(g: &mut G, fi: u32, i: &mir::Inst, f: ValId, fv: &AV, avs: &[AV]) -> Option<AV> {
    let &s = g.site_at.get(&(fi, i.dst))?;
    if !fv.top || g.global_name(fi, f) != Some("Array") {
        return None;
    }
    if !g.global_fixed("Array") {
        g.escape(&AV::site(s));
        return None;
    }
    if !(avs.len() == 1 && avs[0].only_num()) {
        for a in avs {
            g.flow(NK::Elem(s), a);
        }
    }
    Some(AV::site(s))
}

pub(super) fn transfer(g: &mut G, fi: u32, i: &mir::Inst) -> AV {
    let v = |g: &G, x: ValId| g.vals[fi as usize][x as usize].clone();
    let key = |g: &G| g.cls.key.get(&(fi, i.dst)).cloned();
    match &i.op {
        Op::Construct(f, args, nt, text) => {
            if let Some(r) = {
                let avs: Vec<AV> = args.iter().map(|&x| v(g, x)).collect();
                g.bctor_construct(fi, i.dst, *f, &avs)
            } {
                return r; // `new Array(n)`, `new WeakMap()` (predict_bctor.rs)
            }
            let fv = v(g, *f);
            let avs: Vec<AV> = args.iter().map(|&x| v(g, x)).collect();
            if let Some(r) = new_array(g, fi, i, *f, &fv, &avs) {
                return r;
            }
            let ntv = v(g, *nt);
            construct(g, fi, fv, avs, ntv, text == "Super constructor")
        }
        Op::Class(op, xs) => {
            let avs: Vec<AV> = xs.iter().map(|&x| v(g, x)).collect();
            match op {
                ClassOp::MakeClass { derived } => {
                    let Some(&c) = g.site_at.get(&(fi, i.dst)) else { return generic(g, &avs) };
                    let Some(&(_, p)) = g.cls.class.get(&c) else { return generic(g, &avs) };
                    let kp = g.key("prototype");
                    g.flow(NK::Field(c, kp), &AV::site(p));
                    let kc = g.key("constructor");
                    g.flow(NK::Field(p, kc), &AV::site(c));
                    let inst = g.cls.inst_of[&c];
                    g.flow(NK::Meta(inst, PROTO), &AV::site(p));
                    if let Some(&fresh) = g.cls.ta_fresh.get(&c) {
                        g.flow(NK::Meta(fresh, PROTO), &AV::site(p));
                    }
                    if *derived {
                        let par = avs.get(1).cloned().unwrap_or_else(AV::top);
                        g.flow(NK::Meta(c, PARENT), &par);
                        // the prototype's [[Prototype]]: the parents' prototypes (null or a non-class parent: unknown)
                        // (`extends undefined` throws: an undefined parent adds nothing; null and other values: unknown)
                        let pp = if par.top || par.prim & !P_UNDEF != 0 || par.objs.is_empty() || !par.objs.iter().all(|s| g.cls.class.contains_key(s)) {
                            g.escape(&par);
                            AV::top()
                        } else {
                            let mut a = AV::default();
                            for s in &par.objs {
                                a.join(&AV::site(g.cls.class[s].1));
                            }
                            a
                        };
                        g.flow(NK::Meta(p, PROTO), &pp);
                    }
                    AV::site(c)
                }
                ClassOp::DefineMethod { kind, .. } => {
                    if matches!(kind, MethodKind::Method) {
                        define(g, &avs[0], key(g), &avs[2]);
                    } else {
                        // an accessor: kept in its own field; the target must be the site the class body names statically
                        // (otherwise reads / writes of the key would not know to call it)
                        let k = key(g);
                        // a static accessor (on the class site): reads / writes of the class's members do not call it
                        // (get_site / set_site model prototype and instance sites only) — runs from code we do not follow
                        if avs[0].objs.iter().any(|s| g.cls.class.contains_key(s)) {
                            g.escape(&avs[2]);
                        }
                        let known = k.as_ref().is_some_and(|k| !avs[0].top && avs[0].prim == 0 && avs[0].objs.iter().all(|&s| is_accessor(g, s, k)));
                        match k {
                            Some(k) if known => define(g, &avs[0], Some(acc_key(matches!(kind, MethodKind::Getter), &k)), &avs[2]),
                            _ => {
                                g.escape(&avs[0]);
                                g.escape(&avs[2]);
                            }
                        }
                    }
                    AV::prim(P_UNDEF)
                }
                ClassOp::DefineField => {
                    // a field of a derived class whose super() returned an unknown object: maybe Object.prototype (any other
                    // target of DefineField / DefineMethod is an object the class or the literal has just made)
                    if avs[0].top && g.cls.init.get(&fi).is_none_or(|i| i.derived) {
                        g.write_unknown(key(g).as_deref());
                    }
                    let val = if g.cls.shadowed.contains(&(fi, i.dst)) { AV::default() } else { avs[2].clone() };
                    define(g, &avs[0], key(g), &val);
                    AV::prim(P_UNDEF)
                }
                // a private name's value: nothing but these operations reaches it (an accessor's functions: not followed)
                ClassOp::PrivGet(d) if !g.cls.priv_acc.contains(d) => g.read(NK::Priv(*d)),
                ClassOp::PrivSet(d) | ClassOp::PrivAdd { name: d, .. } if !g.cls.priv_acc.contains(d) => {
                    if !g.cls.shadowed.contains(&(fi, i.dst)) {
                        g.flow(NK::Priv(*d), &avs[2]);
                    }
                    AV::prim(P_UNDEF)
                }
                ClassOp::PrivGet(_) | ClassOp::PrivSet(_) | ClassOp::PrivAdd { .. } | ClassOp::PrivAddAccessor(_) => generic(g, &avs),
                ClassOp::PrivHas => AV::prim(P_BOOL),
                ClassOp::GetProto => get_proto(g, &avs[0]),
                ClassOp::BindThis => avs[1].clone(),
                ClassOp::CheckThis => avs[0].clone(),
                ClassOp::Hole => AV::prim(P_UNDEF),
                ClassOp::DerivedResult => {
                    // (an object returned is the result; here the typed array / DataView a constructor made, which returns nothing else)
                    if !avs[0].top && avs[0].prim == 0 && !avs[0].objs.is_empty() && avs[0].objs.iter().all(|s| g.cls.ta_elems.contains_key(s) || g.cls.dv_sites.contains(s)) {
                        avs[0].clone()
                    } else if avs[0].top || !avs[0].objs.is_empty() {
                        generic(g, &avs)
                    } else {
                        avs[1].clone()
                    }
                }
                ClassOp::GetSuper => {
                    let (home, recv) = (&avs[0], &avs[2]);
                    match key(g) {
                        Some(k) if !home.top && home.prim == 0 && !home.objs.is_empty() && home.objs.iter().all(|s| g.cls.proto_class.contains_key(s)) => {
                            let mut r = AV::default();
                            for &p in &home.objs.clone() {
                                let x = chain(g, p, &k, 0);
                                if x.unk {
                                    g.escape(recv);
                                }
                                if !x.getters.is_empty() {
                                    let y = g.call_value(&x.getters, &[], recv);
                                    r.join(&y);
                                }
                                r.join(&x.val);
                            }
                            r
                        }
                        _ => generic(g, &avs),
                    }
                }
                _ => unreachable!("predict_class: not a dispatched class operation"),
            }
        }
        _ => unreachable!("predict_class: not a dispatched instruction"),
    }
}

/// DefineMethod / DefineField: a data property of the target
fn define(g: &mut G, t: &AV, key: Option<String>, val: &AV) {
    if t.top {
        g.escape(val);
        return;
    }
    match key {
        Some(k) => g.define_own(t, &k, val),
        None => {
            for &s in &t.objs {
                g.unsealed[s as usize] = true;
                g.flow(NK::Dyn(s), val);
            }
        }
    }
}

/// [[GetPrototypeOf]]: the parent of a derived class site, the prototype link of a prototype / instance site
fn get_proto(g: &mut G, x: &AV) -> AV {
    // (of undefined: throws — a class binding read before its initialization adds nothing)
    if x.top || x.prim & !P_UNDEF != 0 {
        return AV::top();
    }
    let mut r = AV::default();
    for &s in &x.objs.clone() {
        let derived = g.cls.class.get(&s).and_then(|(ct, _)| g.cls.init.get(ct)).map(|i| i.derived);
        let a = match derived {
            Some(true) => g.read(NK::Meta(s, PARENT)),
            Some(false) => AV::top(), // Function.prototype
            None if g.cls.proto_class.contains_key(&s) || g.cls.inst.contains(&s) => {
                let a = g.read(NK::Meta(s, PROTO));
                if a.objs.is_empty() && !a.top { AV::top() } else { a } // Object.prototype
            }
            None => AV::top(),
        };
        r.join(&a);
    }
    r
}

/// The constructor chain of class site `c` on instance `this`: a derived class without a constructor first constructs its
/// parent with the same arguments (the runtime's `constructor(...args) { super(...args); }`, emit_c.rs
/// ClassDerivedDefault), then runs its field initializers. Err: not modeled (new.target used, an object returned, a parent
/// that is not a class).
fn construct_on(g: &mut G, c: u32, avs: &[AV], this: &AV, depth: u32) -> Result<(), ()> {
    let ct = g.cls.class[&c].0;
    let inst = g.cls.inst_of[&c];
    let ta = g.cls.ta_elems.contains_key(&inst) || g.cls.dv_sites.contains(&inst);
    if !ta && !g.cls.init.get(&ct).is_some_and(|i| i.nt_ok) || depth > MAX_DEPTH {
        return Err(());
    }
    let default_derived = g.funcs[ct as usize].kind == FnKind::ClassDerivedDefault;
    if default_derived {
        let par = g.read(NK::Meta(c, PARENT));
        if par.top || par.prim & !P_UNDEF != 0 || !par.objs.iter().all(|s| g.cls.class.contains_key(s)) {
            return Err(());
        }
        for &p in &par.objs.clone() {
            construct_on(g, p, avs, this, depth + 1)?;
        }
    }
    let r = g.call_fn(ct, if default_derived { &[] } else { avs }, this);
    // a constructor that may return an object (other than its own `this`) replaces the instance
    if !g.cls.init.get(&ct).is_some_and(|i| i.own_this) && (r.top || r.objs.iter().any(|o| !this.objs.contains(o))) {
        return Err(());
    }
    Ok(())
}

/// [[Construct]](f, args, newTarget) — `sup`: the `super(...)` of a derived constructor
fn construct(g: &mut G, fi: u32, fv: AV, avs: Vec<AV>, ntv: AV, sup: bool) -> AV {
    let bail = |g: &mut G, this: Option<&AV>| {
        let mut all = avs.clone();
        all.push(fv.clone());
        all.push(ntv.clone());
        if let Some(t) = this {
            all.push(t.clone());
        }
        generic(g, &all)
    };
    // (`new` of a primitive throws: an undefined callee — a class variable not yet initialized — adds nothing)
    // (with constructor functions on: a site that is no function — an object / array literal joined into the callee, as
    // `module.exports` starts as {} before `module.exports = F` — throws a TypeError as a callee: it adds nothing)
    let fctor = g.opts.fctor && !sup;
    let callable = |g: &G, s: &u32| g.cls.class.contains_key(s) || fctor && g.cls.fctor.contains_key(s);
    let inert = |g: &G, s: &u32| fctor && !g.esc[*s as usize] && matches!(g.sites[*s as usize], SiteKind::Obj(..) | SiteKind::Arr);
    if fv.top || fv.prim & !P_UNDEF != 0 || !fv.objs.iter().all(|s| callable(g, s) || inert(g, s)) {
        return bail(g, None);
    }
    // Subscribe to escape of any inert site we filtered out (`G::escape` wakes readers of `site_nodes[s]`).
    for &s in &fv.objs {
        if !callable(g, &s) {
            let _ = g.read(NK::Dyn(s));
        }
    }
    let fv = AV { objs: fv.objs.iter().copied().filter(|s| callable(g, s)).collect(), ..fv };
    if fv.objs.is_empty() {
        return AV::default();
    }
    let sup_this = if sup {
        let t = g.read(NK::This(fi));
        if t.top {
            return bail(g, Some(&t));
        }
        if t.objs.is_empty() {
            return AV::default(); // the derived constructor has not been reached by a construct yet
        }
        Some(t)
    } else {
        None
    };
    let mut out = AV::default();
    for &c in &fv.objs.clone() {
        if let Some(&(ct, _, inst)) = g.cls.fctor.get(&c) {
            // a constructor function: `this` is its instance site; an object it returns is the result instead
            let this = AV::site(inst);
            let r = g.call_fn(ct, &avs, &this);
            out.join(&this);
            if r.top {
                out.join(&AV::top());
            } else {
                out.join(&AV { objs: r.objs, ..AV::default() });
            }
            continue;
        }
        // `this`: the instance site of the class constructed (super(): the derived constructor's own `this`)
        let this = sup_this.clone().unwrap_or_else(|| AV::site(g.cls.inst_of[&c]));
        if construct_on(g, c, &avs, &this, 0).is_err() {
            return bail(g, Some(&this));
        }
        let is_lib = g.funcs[fi as usize].locs.iter().any(|l| l.url.starts_with("tsn:/lib/"));
        if !sup && !is_lib && ntv == fv && let Some(&fresh) = g.cls.ta_fresh.get(&c) {
            out.join(&AV::site(fresh));
        } else {
            out.join(&this);
        }
    }
    out
}

/// TSN_V2_CHA_WHY: why `method_value` has no answer for `o.k(...)` (receiver `a`), for the CHA census
pub(super) fn method_why(g: &G, a: &AV, k: &str) -> String {
    if a.top {
        return format!("top(objs {})", a.objs.len());
    }
    if a.prim != 0 {
        return format!("prim {:#x} objs {}", a.prim, a.objs.len());
    }
    if a.objs.is_empty() {
        return "empty".into();
    }
    let mut r = Peek(g);
    let mut out = Vec::new();
    for &s in a.objs.iter().take(4) {
        let inst = g.cls.inst.contains(&s);
        let own = field(&mut r, s, k);
        let m = chain(&mut r, s, k, 0);
        out.push(format!(
            "s{s}:{}{}{} own[{}{}] chain[top {} n {} get {}]",
            if inst { "inst" } else { "site" },
            if g.esc[s as usize] { ",esc" } else { "" },
            match &g.sites[s as usize] { SiteKind::Obj(..) => ",obj", SiteKind::Closure(_) => ",fn", _ => "" },
            if own.top { "top " } else { "" },
            own.objs.len(),
            m.val.top,
            m.val.objs.len(),
            m.getters.objs.len()
        ));
    }
    format!("objs {}: {}", a.objs.len(), out.join("; "))
}

/// Class-hierarchy analysis over the receiver's sites (IPred::ProtoDirect): the functions the solve called for `o.k(...)`,
/// own values and the prototype chain, as `call_method` (predict.rs) looks them up. Receivers may also be undefined / null
/// (they throw before any call). The call's arguments flowed into every function found, so its direct entry takes them in
/// its own representations. None: a receiver escaped (unknown code may give it any method; the solve called nothing) or
/// the lookup is not modeled (an accessor, an unmodeled prototype).
pub(super) fn method_cands(g: &G, a: &AV, k: &str) -> Option<AV> {
    if a.top || a.prim & !(P_UNDEF | P_NULL) != 0 || a.objs.is_empty() {
        return None;
    }
    let mut r = Peek(g);
    let mut v = AV::default();
    for &s in &a.objs {
        if g.esc[s as usize] {
            return None;
        }
        v.join(&field(&mut r, s, k));
        match &g.sites[s as usize] {
            SiteKind::Arr => return None,
            SiteKind::Obj(_, keys) if keys.iter().any(|x| x == k) => {}
            _ => {
                if g.cls.class.contains_key(&s) {
                    if g.cls.static_keys.get(&s).is_some_and(|ks| ks.contains(k)) && !is_accessor(&r, s, k) {
                        continue;
                    }
                    return None;
                }
                let own_done = if g.cls.proto_class.contains_key(&s) {
                    if is_accessor(&r, s, k) {
                        return None;
                    }
                    g.cls.proto_keys.get(&s).is_some_and(|ks| ks.contains(k))
                } else if g.cls.inst.contains(&s) {
                    inst_certain(&mut r, s).iter().any(|x| x == k)
                } else if is_fsite(&g.cls, s) && g.opts.fcha {
                    // a constructor function's instance / prototype site: no key is certain, the chain may end at
                    // Object.prototype (undefined: a ProtoDirect's test of the loaded method, not a Direct)
                    false
                } else {
                    return None;
                };
                if own_done {
                    continue;
                }
                let m = chain(&mut r, s, k, 0);
                if m.unk || !m.getters.is_empty() {
                    return None;
                }
                v.join(&m.val);
            }
        }
    }
    Some(v)
}

/// `x instanceof C` runs no code of x or C (docs/design-v2-ir.md §3.5, "instanceof"): every object C may be is a function
/// of the program (a base class or a plain function: its [[Prototype]] is Function.prototype, whose @@hasInstance is
/// non-writable and non-configurable), not escaped (no unknown code gave it an own @@hasInstance or a new prototype),
/// with no own @@hasInstance (`NK::Field(c, "@@hasInstance")`) and no computed-key member (`NK::Dyn(c)`). Then the
/// operator is OrdinaryHasInstance: C.prototype is an own data property (non-configurable on every function), x's
/// prototype chain is walked by [[GetPrototypeOf]] of ordinary objects. A primitive C throws before any code.
pub(super) fn instanceof_plain(g: &mut G, c: &AV) -> bool {
    if c.top {
        return false;
    }
    let kh = g.key("@@hasInstance");
    let kp = g.key("prototype");
    for &s in &c.objs.clone() {
        if g.opts.seal && g.cls.ta_ctors.contains(&s) {
            if g.read(NK::Inh(INH_ALL)).is_empty()
                && g.read(NK::Field(s, kh)).is_empty()
                && g.read(NK::Dyn(s)).is_empty()
                && g.read(NK::Inh(kh)).is_empty()
                && g.read(NK::Inh(kh | INH_G_BIT)).is_empty()
                && g.read(NK::Inh(kh | INH_ACC_BIT)).is_empty()
            {
                continue;
            }
            return false;
        }
        if g.esc[s as usize] || !g.read(NK::Field(s, kh)).is_empty() || !g.read(NK::Dyn(s)).is_empty() || is_accessor(g, s, "@@hasInstance") {
            return false;
        }
        match g.sites[s as usize] {
            SiteKind::Closure(_) => {
                let derived = g.cls.class.get(&s).and_then(|(ct, _)| g.cls.init.get(ct)).is_none_or(|i| i.derived);
                if g.cls.class.contains_key(&s) && derived {
                    return false;
                }
                if let Some(&(_, ps, inst)) = g.cls.fctor.get(&s) {
                    // Record readers on prototype/instance site nodes so `closed_fctor_inst` narrowing re-runs if any escapes or is shared.
                    let _ = g.read(NK::Field(s, kp));
                    let _ = g.read(NK::Dyn(ps));
                    let _ = g.read(NK::Dyn(inst));
                }
            }
            // As in `construct` (`inert`): an unescaped plain object/array literal (e.g. `module.exports` starting as `{}`
            // before `module.exports = F`) with no `@@hasInstance` on it or Object.prototype throws a TypeError in `instanceof`
            // without running any user code.
            SiteKind::Obj(_, ref keys)
                if g.opts.fctor
                    && !keys.iter().any(|k| k == "__proto__")
                    && !g.cls.inst.contains(&s)
                    && !g.cls.proto_class.contains_key(&s)
                    && !is_fsite(&g.cls, s)
                    && !g.cls.ta_elems.contains_key(&s) =>
            {
                let up = objproto(g, "@@hasInstance");
                if up.unk || up.val != AV::prim(P_UNDEF) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// When `c` in `x instanceof c` can only succeed as `OrdinaryHasInstance` on a closed constructor function whose prototype
/// site `ps` and instance site `inst` are unescaped and unshared (`!fproto_shared.contains(&ps)`), returns `Some(inst)`.
pub(super) fn closed_fctor_inst(g: &G, c: &AV) -> Option<u32> {
    if !g.opts.fctor || c.is_empty() || c.top || c.objs.is_empty() {
        return None;
    }
    let mut r = Peek(g);
    let mut found = None;
    for &s in &c.objs {
        if g.esc[s as usize] || !field(&mut r, s, "@@hasInstance").is_empty() || !r.rd(NK::Dyn(s)).is_empty() || is_accessor(&r, s, "@@hasInstance") {
            return None;
        }
        match g.sites[s as usize] {
            SiteKind::Closure(_) => {
                let &(_, ps, inst) = g.cls.fctor.get(&s)?;
                if g.esc[ps as usize] || g.esc[inst as usize] || g.fproto_shared.contains(&ps) {
                    return None;
                }
                let pv = field(&mut r, s, "prototype");
                if pv.top || pv.prim != 0 || pv.objs != [ps] {
                    return None;
                }
                if let Some(prev) = found
                    && prev != inst
                {
                    return None;
                }
                found = Some(inst);
            }
            SiteKind::Obj(_, ref keys)
                if !keys.iter().any(|k| k == "__proto__")
                    && !g.cls.inst.contains(&s)
                    && !g.cls.proto_class.contains_key(&s)
                    && !is_fsite(&g.cls, s)
                    && !g.cls.ta_elems.contains_key(&s) =>
            {
                let up = objproto(&mut r, "@@hasInstance");
                if up.unk || up.val != AV::prim(P_UNDEF) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    found
}

/// Inline slot capacity for constructor function `f`: when instances of `f` are constructed (`n_written > 0`), expand
/// `inst_hint` up to 32 to fit all named instance fields seen by the solve and `finit` (staying consistent with
/// `finst_keys_proven_`'s `cap - 1` overflow truncation rule when total fields exceed `cap`).
pub(super) fn fctor_cap(g: &G, f: u32) -> Option<u32> {
    if !g.opts.fctor {
        return None;
    }
    let mut best = g.funcs[f as usize].inst_hint;
    let Some(insts) = g.cls.fctor_by_fn.get(&f) else {
        return Some(best);
    };
    let init_keys = g.cls.finit.get(&f);
    for &inst in insts {
        let mut n_written = 0usize;
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        for &n in &g.site_nodes[inst as usize] {
            if let NK::Field(s, ki) = g.node_keys[n as usize]
                && s == inst
                && !g.nodes[n as usize].is_empty()
            {
                let k = g.keys[ki as usize].as_str();
                if k != "__proto__" && !is_priv(k) && seen.insert(k) {
                    n_written += 1;
                }
            }
        }
        if n_written > 0 {
            let mut total = n_written;
            if let Some(ks) = init_keys {
                for k in ks {
                    if k != "__proto__" && !is_priv(k) && seen.insert(k.as_str()) {
                        total += 1;
                    }
                }
            }
            best = best.max((total as u32).min(32));
        }
    }
    Some(best)
}

/// Statically single-assigned function bindings across MIR (module funcs, once-stored module vars, once-stored cells, and
/// by-value closure slots), used to resolve `this instanceof F` and direct helper `.call` / `.apply` in `fctor_init_of`.
struct FixedFns {
    fidx: FxHashMap<DeclId, u32>,
    modvar: FxHashMap<DeclId, u32>,
    localcell: FxHashMap<(u32, ValId), u32>,
    envcell: FxHashMap<(u32, u32), u32>,
    envval: FxHashMap<(u32, u32), u32>,
}

impl FixedFns {
    fn build(funcs: &[mir::Func], fidx: &FxHashMap<DeclId, u32>) -> Self {
        let mut mod_counts: FxHashMap<DeclId, (u32, Option<u32>)> = FxHashMap::default();
        let mut eval_mods: FxHashSet<DeclId> = FxHashSet::default();
        let mut written_env: FxHashSet<(u32, u32)> = FxHashSet::default();
        for (fi, f) in funcs.iter().enumerate() {
            let fi = fi as u32;
            let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
            let mut env_slots: FxHashMap<ValId, u32> = FxHashMap::default();
            for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
                def.insert(i.dst, &i.op);
                if let Op::EnvCell(s) = &i.op {
                    env_slots.insert(i.dst, *s);
                } else if let Op::EvalMods(steps) = &i.op {
                    for st in steps {
                        eval_mods.insert(st.flag);
                    }
                }
            }
            for b in &f.blocks {
                for i in &b.insts {
                    match &i.op {
                        Op::LoadCell(c) if env_slots.contains_key(c) => {}
                        op => {
                            for x in operands(op) {
                                if let Some(&s) = env_slots.get(&x) {
                                    written_env.insert((fi, s));
                                }
                            }
                        }
                    }
                }
                for (_, a) in mir::edges(b) {
                    for x in a {
                        if let Some(&s) = env_slots.get(x) {
                            written_env.insert((fi, s));
                        }
                    }
                }
                if let Term::Branch(x, ..) | Term::Return(x) | Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } = &b.term
                    && let Some(&s) = env_slots.get(x)
                {
                    written_env.insert((fi, s));
                }
            }
            let mut acyc: Option<Vec<bool>> = None;
            for (bi, b) in f.blocks.iter().enumerate() {
                for i in &b.insts {
                    if let Op::StoreModVar(d, rhs) = &i.op {
                        let target = if f.is_init && acyc.get_or_insert_with(|| acyclic(f))[bi] {
                            match def.get(rhs) {
                                Some(Op::FuncObj(td) | Op::MakeClosure(td, _)) => fidx.get(td).copied(),
                                _ => None,
                            }
                        } else {
                            None
                        };
                        let e = mod_counts.entry(*d).or_insert((0, None));
                        e.0 += 1;
                        e.1 = if e.0 == 1 { target } else { None };
                    }
                }
            }
        }
        let modvar: FxHashMap<DeclId, u32> = mod_counts
            .into_iter()
            .filter_map(|(d, (cnt, t))| (cnt == 1 && !eval_mods.contains(&d)).then_some(t).flatten().map(|fi| (d, fi)))
            .collect();

        let mut localcell: FxHashMap<(u32, ValId), u32> = FxHashMap::default();
        for (efi, ef) in funcs.iter().enumerate() {
            let efi = efi as u32;
            let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
            for i in ef.blocks.iter().flat_map(|b| b.insts.iter()) {
                def.insert(i.dst, &i.op);
            }
            let mut cells: FxHashMap<ValId, (u32, Option<u32>, bool)> = FxHashMap::default();
            for i in ef.blocks.iter().flat_map(|b| b.insts.iter()) {
                if let Op::NewCell(iv) = &i.op
                    && matches!(def.get(iv), Some(Op::Const(Const::Undef)))
                {
                    cells.insert(i.dst, (0, None, true));
                }
            }
            if cells.is_empty() {
                continue;
            }
            let acyc = acyclic(ef);
            for (bi, b) in ef.blocks.iter().enumerate() {
                for i in &b.insts {
                    match &i.op {
                        Op::NewCell(_) | Op::LoadCell(_) => {}
                        Op::StoreCell(c, rhs) => {
                            if let Some(st) = cells.get_mut(rhs) {
                                st.2 = false;
                            }
                            if let Some(st) = cells.get_mut(c) {
                                st.0 += 1;
                                let target = if st.0 == 1 && acyc[bi] {
                                    match def.get(rhs) {
                                        Some(Op::MakeClosure(td, _) | Op::FuncObj(td)) => fidx.get(td).copied(),
                                        _ => None,
                                    }
                                } else {
                                    None
                                };
                                if target.is_some() {
                                    st.1 = target;
                                } else {
                                    st.2 = false;
                                }
                            }
                        }
                        Op::MakeClosure(cid, caps) => {
                            let cfi = fidx.get(cid).copied();
                            for (slot, cv) in caps.iter().enumerate() {
                                if let Some(st) = cells.get_mut(cv)
                                    && !cfi.is_some_and(|cf| !written_env.contains(&(cf, slot as u32)))
                                {
                                    st.2 = false;
                                }
                            }
                        }
                        op => {
                            for x in operands(op) {
                                if let Some(st) = cells.get_mut(&x) {
                                    st.2 = false;
                                }
                            }
                        }
                    }
                }
                for (_, a) in mir::edges(b) {
                    for x in a {
                        if let Some(st) = cells.get_mut(x) {
                            st.2 = false;
                        }
                    }
                }
                if let Term::Branch(x, ..) | Term::Return(x) | Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } = &b.term
                    && let Some(st) = cells.get_mut(x)
                {
                    st.2 = false;
                }
            }
            for (cv, (cnt, target, ok)) in cells {
                if ok && cnt == 1
                    && let Some(tfi) = target
                {
                    localcell.insert((efi, cv), tfi);
                }
            }
        }

        let mut envcell_cand: FxHashMap<(u32, u32), Option<u32>> = FxHashMap::default();
        let mut envval_cand: FxHashMap<(u32, u32), Option<u32>> = FxHashMap::default();
        for (efi, ef) in funcs.iter().enumerate() {
            let efi = efi as u32;
            let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
            for i in ef.blocks.iter().flat_map(|b| b.insts.iter()) {
                def.insert(i.dst, &i.op);
            }
            for i in ef.blocks.iter().flat_map(|b| b.insts.iter()) {
                if let Op::MakeClosure(cid, caps) = &i.op
                    && let Some(&cfi) = fidx.get(cid)
                {
                    for (slot, &cv) in caps.iter().enumerate() {
                        let slot = slot as u32;
                        let ec_t = (!written_env.contains(&(cfi, slot))).then(|| localcell.get(&(efi, cv)).copied()).flatten();
                        envcell_cand
                            .entry((cfi, slot))
                            .and_modify(|cur| {
                                if *cur != ec_t {
                                    *cur = None;
                                }
                            })
                            .or_insert(ec_t);
                        let ev_t = match def.get(&cv) {
                            Some(Op::MakeClosure(td, _) | Op::FuncObj(td)) => fidx.get(td).copied(),
                            Some(Op::LoadCell(c)) => localcell.get(&(efi, *c)).copied(),
                            _ => None,
                        };
                        envval_cand
                            .entry((cfi, slot))
                            .and_modify(|cur| {
                                if *cur != ev_t {
                                    *cur = None;
                                }
                            })
                            .or_insert(ev_t);
                    }
                }
            }
        }
        Self {
            fidx: fidx.clone(),
            modvar,
            localcell,
            envcell: envcell_cand.into_iter().filter_map(|(k, v)| v.map(|t| (k, t))).collect(),
            envval: envval_cand.into_iter().filter_map(|(k, v)| v.map(|t| (k, t))).collect(),
        }
    }

    fn resolve(&self, fi: u32, v: ValId, def: &FxHashMap<ValId, &Op>) -> Option<u32> {
        match def.get(&v)? {
            Op::FuncObj(d) | Op::MakeClosure(d, _) => self.fidx.get(d).copied(),
            Op::LoadModVar(d) => self.modvar.get(d).copied(),
            Op::EnvVal(slot) => self.envval.get(&(fi, *slot)).copied(),
            Op::LoadCell(c) => match def.get(c) {
                Some(Op::EnvCell(slot)) => self.envcell.get(&(fi, *slot)).copied(),
                _ => self.localcell.get(&(fi, *c)).copied(),
            },
            _ => None,
        }
    }
}

/// True when `v_io` (`this instanceof F`) in `f` is only negated (`UnOp::Not`) and/or branched on (`Term::Branch`), never
/// escaping or flowing into any other value.
fn io_only_branch(f: &mir::Func, v_io: ValId) -> bool {
    let mut allowed: FxHashSet<ValId> = FxHashSet::default();
    allowed.insert(v_io);
    for b in &f.blocks {
        for i in &b.insts {
            if let Op::Unary(UnOp::Not, x) | Op::Truthy(x) = &i.op
                && allowed.contains(x)
            {
                allowed.insert(i.dst);
            }
        }
    }
    for b in &f.blocks {
        for i in &b.insts {
            if matches!(&i.op, Op::Unary(UnOp::Not, x) | Op::Truthy(x) if allowed.contains(x)) {
                continue;
            }
            if operands(&i.op).iter().any(|x| allowed.contains(x)) {
                return false;
            }
        }
        for (_, a) in mir::edges(b) {
            if a.iter().any(|x| allowed.contains(x)) {
                return false;
            }
        }
        if let Term::Return(x) | Term::Throw(x, ..) | Term::Yield { val: x, .. } | Term::Await { val: x, .. } = &b.term
            && allowed.contains(x)
        {
            return false;
        }
    }
    true
}

fn merge_guards(dst: &mut FInitGuards, src: FInitGuards) {
    dst.instanceof_self |= src.instanceof_self;
    for h in src.helpers {
        if !dst.helpers.contains(&h) {
            dst.helpers.push(h);
        }
    }
}

/// Strictly conservative init-prefix analysis for a constructor function `root_fi` (`Tab::finit`):
/// - skips `if (!(this instanceof F))` under `new F` (guarded by `FInitGuards::instanceof_self`);
/// - follows direct known helper calls `h.call(this, ...)` and `h.apply(this, arguments)` (bounded depth <= 2, guarded by
///   `FInitGuards::helpers`, and recording `h` in `finit_helpers` so `finst_slot` never bypasses addkey inside `h`);
/// - across non-`this` branches (bounded depth <= 3), keeps the longest common ordered prefix added on every arm.
fn fctor_init_of(root_fi: u32, funcs: &[mir::Func], fixed: &FixedFns) -> (Vec<String>, FInitGuards, FxHashSet<u32>) {
    fn walk_fn(fi: u32, root_fi: u32, call_depth: u32, funcs: &[mir::Func], fixed: &FixedFns) -> (Vec<String>, bool, FInitGuards, FxHashSet<u32>) {
        let f = &funcs[fi as usize];
        if f.blocks.is_empty()
            || f.blocks.iter().flat_map(|b| b.insts.iter()).any(|i| matches!(i.op, Op::NewTarget | Op::Class(..)))
        {
            return (Vec::new(), false, FInitGuards::default(), FxHashSet::default());
        }
        let mut def: FxHashMap<ValId, &Op> = FxHashMap::default();
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            def.insert(i.dst, &i.op);
        }
        let rest_local_set = super::args_local_info(f).map(|(s, _)| s).unwrap_or_default();
        // Also recognize an unmutated `MakeArguments(Param(nfixed))` used only in `.apply(this, arguments)`
        let mut raw_args_obj: FxHashSet<ValId> = FxHashSet::default();
        if f.rest && f.nparams > 0 {
            let mut rest_p: FxHashSet<ValId> = FxHashSet::default();
            for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
                if matches!(i.op, Op::Param(n) if n + 1 == f.nparams) {
                    rest_p.insert(i.dst);
                }
            }
            for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
                if let Op::Prim(Prim::MakeArguments, xs) = &i.op
                    && xs.len() == 1
                    && rest_p.contains(&xs[0])
                {
                    let only_apply = f.blocks.iter().all(|b| {
                        b.insts.iter().all(|j| match &j.op {
                            Op::CallMethod(_, m, a, None) if m == "apply" && a.len() == 2 && a[1] == i.dst && a[0] != i.dst => true,
                            op => !operands(op).contains(&i.dst),
                        }) && !mir::edges(b).iter().any(|(_, a)| a.contains(&i.dst))
                            && !matches!(&b.term, Term::Branch(x, ..) | Term::Return(x) | Term::Throw(x, ..) if *x == i.dst)
                    });
                    if only_apply {
                        raw_args_obj.insert(i.dst);
                    }
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn walk_blk(
            fi: u32,
            root_fi: u32,
            call_depth: u32,
            branch_depth: u32,
            mut bi: usize,
            mut seen: Vec<bool>,
            mut this_vals: FxHashSet<ValId>,
            mut instof_vals: FxHashMap<ValId, bool>,
            mut keys: Vec<String>,
            mut guards: FInitGuards,
            mut helpers: FxHashSet<u32>,
            f: &mir::Func,
            def: &FxHashMap<ValId, &Op>,
            rest_local_set: &FxHashSet<ValId>,
            raw_args_obj: &FxHashSet<ValId>,
            funcs: &[mir::Func],
            fixed: &FixedFns,
        ) -> (Vec<String>, bool, FInitGuards, FxHashSet<u32>) {
            let dies = |t: mir::BlockId, this_vals: &FxHashSet<ValId>| {
                let tb = &f.blocks[t as usize];
                tb.params.is_empty()
                    && matches!(&tb.term, Term::Throw(x, _, _) if !this_vals.contains(x))
                    && tb.insts.iter().all(|i| !matches!(i.exc, mir::Exc::To(..)) && !matches!(i.op, Op::This | Op::Class(..)) && !operands(&i.op).iter().any(|x| this_vals.contains(x)))
            };
            loop {
                if seen[bi] {
                    return (keys, false, guards, helpers);
                }
                seen[bi] = true;
                let b = &f.blocks[bi];
                for i in &b.insts {
                    if matches!(i.exc, mir::Exc::To(..)) {
                        return (keys, false, guards, helpers);
                    }
                    let ops = operands(&i.op);
                    let uses_this = ops.iter().any(|x| this_vals.contains(x));
                    match &i.op {
                        Op::This => {
                            this_vals.insert(i.dst);
                        }
                        Op::SetProp(o, k, x) if this_vals.contains(o) && !this_vals.contains(x) => {
                            if k == "__proto__" {
                                return (keys, false, guards, helpers);
                            }
                            if !keys.contains(k) {
                                keys.push(k.clone());
                            }
                        }
                        Op::GetProp(o, k) if this_vals.contains(o) && keys.contains(k) => {}
                        Op::Bin(BinOp::InstanceOf, tv, fv)
                            if fi == root_fi
                                && call_depth == 0
                                && this_vals.contains(tv)
                                && !this_vals.contains(fv)
                                && fixed.resolve(fi, *fv, def) == Some(root_fi)
                                && io_only_branch(f, i.dst) =>
                        {
                            guards.instanceof_self = true;
                            instof_vals.insert(i.dst, true);
                        }
                        Op::Unary(UnOp::Not, x) if instof_vals.contains_key(x) => {
                            let p = instof_vals[x];
                            instof_vals.insert(i.dst, !p);
                        }
                        Op::Truthy(x) if instof_vals.contains_key(x) => {
                            let p = instof_vals[x];
                            instof_vals.insert(i.dst, p);
                        }
                        Op::CallMethod(cal, m, args, None)
                            if call_depth < 2
                                && !this_vals.contains(cal)
                                && ((m == "call" && !args.is_empty() && this_vals.contains(&args[0]) && !args[1..].iter().any(|a| this_vals.contains(a)))
                                    || (m == "apply" && args.len() == 2 && this_vals.contains(&args[0]) && raw_args_obj.contains(&args[1]))) =>
                        {
                            let Some(h_fi) = fixed.resolve(fi, *cal, def).filter(|&h| h != root_fi && h != fi) else {
                                return (keys, false, guards, helpers);
                            };
                            let hf = &funcs[h_fi as usize];
                            if hf.kind != FnKind::Normal || hf.gk != crate::hir::GenKind::None {
                                return (keys, false, guards, helpers);
                            }
                            let (h_keys, h_closed, h_guards, h_helpers) = walk_fn(h_fi, root_fi, call_depth + 1, funcs, fixed);
                            if h_guards.instanceof_self || (h_keys.is_empty() && !h_closed) {
                                return (keys, false, guards, helpers);
                            }
                            let m_static = if m == "call" { "call" } else { "apply" };
                            if !guards.helpers.contains(&(h_fi, m_static)) {
                                guards.helpers.push((h_fi, m_static));
                            }
                            merge_guards(&mut guards, h_guards);
                            helpers.insert(h_fi);
                            helpers.extend(h_helpers);
                            for hk in h_keys {
                                if !keys.contains(&hk) {
                                    keys.push(hk);
                                }
                            }
                            this_vals.insert(i.dst);
                            if !h_closed {
                                return (keys, false, guards, helpers);
                            }
                        }
                        Op::Prim(Prim::ApplyArgs, xs)
                            if call_depth < 2
                                && xs.len() == 3
                                && !this_vals.contains(&xs[0])
                                && this_vals.contains(&xs[1])
                                && rest_local_set.contains(&xs[2]) =>
                        {
                            let Some(h_fi) = fixed.resolve(fi, xs[0], def).filter(|&h| h != root_fi && h != fi) else {
                                return (keys, false, guards, helpers);
                            };
                            let hf = &funcs[h_fi as usize];
                            if hf.kind != FnKind::Normal || hf.gk != crate::hir::GenKind::None {
                                return (keys, false, guards, helpers);
                            }
                            let (h_keys, h_closed, h_guards, h_helpers) = walk_fn(h_fi, root_fi, call_depth + 1, funcs, fixed);
                            if h_guards.instanceof_self || (h_keys.is_empty() && !h_closed) {
                                return (keys, false, guards, helpers);
                            }
                            if !guards.helpers.contains(&(h_fi, "apply")) {
                                guards.helpers.push((h_fi, "apply"));
                            }
                            merge_guards(&mut guards, h_guards);
                            helpers.insert(h_fi);
                            helpers.extend(h_helpers);
                            for hk in h_keys {
                                if !keys.contains(&hk) {
                                    keys.push(hk);
                                }
                            }
                            this_vals.insert(i.dst);
                            if !h_closed {
                                return (keys, false, guards, helpers);
                            }
                        }
                        _ if !uses_this => {}
                        _ => return (keys, false, guards, helpers),
                    }
                }
                match &b.term {
                    Term::Jump(t, a) if !a.iter().any(|x| this_vals.contains(x)) => bi = *t as usize,
                    Term::Return(_) => return (keys, true, guards, helpers),
                    Term::Branch(c, t, ta, e, ea) if !ta.iter().chain(ea.iter()).any(|x| this_vals.contains(x)) => {
                        if let Some(&pol) = instof_vals.get(c) {
                            bi = if pol { *t } else { *e } as usize;
                            continue;
                        }
                        if this_vals.contains(c) {
                            return (keys, false, guards, helpers);
                        }
                        if dies(*e, &this_vals) {
                            bi = *t as usize;
                        } else if dies(*t, &this_vals) {
                            bi = *e as usize;
                        } else if branch_depth < 3 {
                            let base_len = keys.len();
                            let (kt, ct, gt, ht) = walk_blk(
                                fi,
                                root_fi,
                                call_depth,
                                branch_depth + 1,
                                *t as usize,
                                seen.clone(),
                                this_vals.clone(),
                                instof_vals.clone(),
                                keys.clone(),
                                FInitGuards::default(),
                                FxHashSet::default(),
                                f,
                                def,
                                rest_local_set,
                                raw_args_obj,
                                funcs,
                                fixed,
                            );
                            let (ke, ce, ge, he) = walk_blk(
                                fi,
                                root_fi,
                                call_depth,
                                branch_depth + 1,
                                *e as usize,
                                seen,
                                this_vals,
                                instof_vals,
                                keys.clone(),
                                FInitGuards::default(),
                                FxHashSet::default(),
                                f,
                                def,
                                rest_local_set,
                                raw_args_obj,
                                funcs,
                                fixed,
                            );
                            let n = kt.iter().zip(&ke).take_while(|(a, b)| a == b).count();
                            if n > base_len {
                                keys.clear();
                                keys.extend_from_slice(&kt[..n]);
                                merge_guards(&mut guards, gt);
                                merge_guards(&mut guards, ge);
                                helpers.extend(ht);
                                helpers.extend(he);
                                let both_closed = ct && ce && kt.len() == n && ke.len() == n;
                                return (keys, both_closed, guards, helpers);
                            }
                            return (keys, false, guards, helpers);
                        } else {
                            return (keys, false, guards, helpers);
                        }
                    }
                    _ => return (keys, false, guards, helpers),
                }
            }
        }

        walk_blk(
            fi,
            root_fi,
            call_depth,
            0,
            0,
            vec![false; f.blocks.len()],
            FxHashSet::default(),
            FxHashMap::default(),
            Vec::new(),
            FInitGuards::default(),
            FxHashSet::default(),
            f,
            &def,
            &rest_local_set,
            &raw_args_obj,
            funcs,
            fixed,
        )
    }

    let (keys, _, guards, helpers) = walk_fn(root_fi, root_fi, 0, funcs, fixed);
    (keys, guards, helpers)
}
