//! The built-ins sealed at run time (opt `seal`, rt/tsn2_closed.h `tsn2_seal_write`): a write to a built-in prototype,
//! a built-in constructor or a built-in global object (Math, JSON, Reflect, …) stops the program, so the facts about their
//! keys (`NK::Inh`) hold without a whole-program inference of which unknown receivers may be one. Two ways out:
//! - the exception table: the patches the program makes in plain sight, `X.prototype.k = v`, `X.k = v` (also `X.k ??= v`),
//!   `Object.defineProperty(X.prototype, "k", d)` / `defineProperties(X.prototype, { k: d })` (Reflect too), X a global
//!   name. Those (object, key) pairs may be written at run time, and the facts of those keys are not assumed;
//! - `WHITELIST`: the statics programs are meant to write (`Error.stackTraceLimit`, ...), the same at run time and here.
use super::*;
use std::sync::Mutex;

/// built-in statics programs write (allowed at run time; the facts of their keys are not assumed)
pub const WHITELIST: &[(&str, &str)] = &[
    ("Error", "stackTraceLimit"),
    ("Error", "prepareStackTrace"),
    ("RegExp", "input"),
    ("RegExp", "$_"),
    ("RegExp", "multiline"),
    ("RegExp", "$*"),
    ("Symbol", "asyncIterator"),
    ("Symbol", "observable"),
    ("Symbol", "dispose"),
    ("Symbol", "asyncDispose"),
    ("Symbol", "metadata"),
    // reflect-metadata installs these through a helper (`exporter(key, value)`: Object.defineProperty(Reflect, key, ...))
    ("Reflect", "decorate"),
    ("Reflect", "metadata"),
    ("Reflect", "defineMetadata"),
    ("Reflect", "hasMetadata"),
    ("Reflect", "hasOwnMetadata"),
    ("Reflect", "getMetadata"),
    ("Reflect", "getOwnMetadata"),
    ("Reflect", "getMetadataKeys"),
    ("Reflect", "getOwnMetadataKeys"),
    ("Reflect", "deleteMetadata"),
];

/// a patch in plain sight: the object (`X` / `X.prototype`), the key, whether it is a definition that may make an accessor or
/// a read-only property (`acc`: a defining built-in whose descriptor is not `{ value, writable: true, ... }`), whether a
/// runtime module (lib) makes it (`lib`: TSN_V2_SEAL_OUT shows it; a module may run its init after the program's first
/// module, so its patches are in the run-time table too)
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Patch {
    pub obj: String,
    pub key: String,
    pub define: bool,
    pub acc: bool,
    pub lib: bool,
}

static TABLE: Mutex<Vec<Patch>> = Mutex::new(Vec::new());

/// the exception table of the program (driver.rs, before the solve): read by the solve and by main's emission
pub fn set_table(funcs: &[mir::Func], mods: &[crate::hir::Module]) {
    *TABLE.lock().unwrap() = collect(funcs, mods);
}
/// the run-time exception table (rt/tsn2_closed.h): "=X.k" (a [[Set]], a new key, a delete) / "dX.k" (also a definition)
pub fn table() -> Vec<String> {
    let mut v: Vec<String> = TABLE.lock().unwrap().iter().map(|p| format!("{}{}.{}", if p.define { "d" } else { "=" }, p.obj, p.key)).collect();
    v.sort();
    v.dedup();
    v
}
/// the keys of the solve whose facts are not assumed (any of them may change at run time: a write the solve does not
/// follow may reach a sealed built-in with one of them): those of the prototypes' patches (`proto`: `NK::Inh(ki)`), those of
/// any patch and the whitelist (`all`: also own keys of built-in global objects, `ki | INH_G_BIT`), those that may become an
/// accessor / read-only (`acc`: those with a definition in plain sight — the run time then lets any definition of the key
/// through, whatever its descriptor)
pub struct Keys {
    pub proto: FxHashSet<String>,
    pub all: FxHashSet<String>,
    pub acc: FxHashSet<String>,
}
fn with_wk(k: &str) -> impl Iterator<Item = String> {
    let wk = k.strip_prefix("Symbol.").map(|w| format!("@@{w}"));
    [Some(k.to_string()), wk].into_iter().flatten()
}
pub fn keys() -> Keys {
    let t = TABLE.lock().unwrap();
    Keys {
        proto: t.iter().filter(|p| p.obj.ends_with(".prototype")).flat_map(|p| with_wk(&p.key)).collect(),
        all: t.iter().flat_map(|p| with_wk(&p.key)).chain(WHITELIST.iter().flat_map(|(_, k)| with_wk(k))).collect(),
        acc: t.iter().filter(|p| p.define).flat_map(|p| with_wk(&p.key)).collect(),
    }
}

// A source-level built-in like Float32Array can lower to LoadModVar
// instead of Global. A patch of its prototype must still invalidate the
// inherited-key facts, including for fresh instances that never escape.
// Use the defining module and the actual class binding, never a user's
// spelling. This only broadens the set of detected patches.
fn bytes_classes(funcs: &[mir::Func], mods: &[crate::hir::Module]) -> FxHashMap<DeclId, String> {
    let mut names = FxHashMap::default();
    let Some(m) = mods.iter().find(|m| m.url == "tsn:/lib/node/internal/bytes.ts") else { return names };
    let id = crate::hir::init_id(&m.path);
    let Some(init) = funcs.iter().find(|f| f.id == id) else { return names };
    let defs: FxHashMap<_, _> = init.blocks.iter().flat_map(|b| &b.insts).map(|i| (i.dst, &i.op)).collect();
    for op in defs.values() {
        let Op::StoreModVar(d, class) = op else { continue };
        let Some(Op::Class(mir::ClassOp::MakeClass { .. }, args)) = defs.get(class) else { continue };
        let Some(Op::MakeClosure(ctor, _)) = args.first().and_then(|v| defs.get(v)) else { continue };
        let Some(c) = funcs.iter().find(|f| f.id == *ctor) else { continue };
        if let Some(&(global, _, _)) = crate::nodelib::GLOBALS.iter()
            .find(|&&(_, module, export)| module == "internal/bytes" && export == c.name.as_str())
        {
            names.insert(*d, global.to_owned());
        }
    }
    names
}

fn collect(funcs: &[mir::Func], mods: &[crate::hir::Module]) -> Vec<Patch> {
    let classes = bytes_classes(funcs, mods);
    let mut out: Vec<Patch> = Vec::new();
    let dbg = std::env::var_os("TSN_V2_SEAL_OUT").is_some();
    for f in funcs {
        let lib = f.locs.iter().any(|l| l.url.starts_with("tsn:/lib/"));
        let defs: FxHashMap<ValId, &Op> = f.blocks.iter().flat_map(|b| b.insts.iter()).map(|i| (i.dst, &i.op)).collect();
        // `X` / `X.prototype`, X a global name
        let obj = |v: ValId| -> Option<String> {
            match defs.get(&v)? {
                Op::Global(n) => Some(n.clone()),
                Op::GetProp(g, p) if p == "prototype" => match defs.get(g)? {
                    Op::Global(n) => Some(format!("{n}.prototype")),
                    Op::LoadModVar(d) if !lib => classes.get(d).map(|n| format!("{n}.prototype")),
                    _ => None,
                },
                _ => None,
            }
        };
        // a constant key: a string, a number (its ToString: an integer), a well-known symbol (`Symbol.x`, as the run time
        // names it; the solve's pseudo key is `@@x`)
        let cstr = |v: ValId| -> Option<String> {
            match defs.get(&v)? {
                Op::Const(mir::Const::Str(s)) => Some(s.clone()),
                Op::Const(mir::Const::Num(n)) if n.fract() == 0.0 && n.abs() < 1e15 => Some(format!("{}", *n as i64)),
                Op::GetProp(g, w) if matches!(defs.get(g), Some(Op::Global(n)) if n == "Symbol") => Some(format!("Symbol.{w}")),
                _ => None,
            }
        };
        // a descriptor that is a plain writable data property: `{ value: v, writable: true, ... }` (no get / set)
        let data = |v: ValId| -> bool {
            match defs.get(&v) {
                Some(Op::NewObj(ks, vs)) => {
                    !ks.iter().any(|k| k == "get" || k == "set")
                        && ks.iter().zip(vs).any(|(k, &x)| k == "writable" && matches!(defs.get(&x), Some(Op::Const(mir::Const::Bool(true)))))
                }
                _ => false,
            }
        };
        let mut add = |o: String, k: String, define: bool, acc: bool| {
            if dbg {
                eprintln!("seal: patch {o}.{k} in {}{}{}", f.name, if define { " (define)" } else { "" }, if lib { " (lib)" } else { "" });
            }
            out.push(Patch { obj: o, key: k, define, acc, lib });
        };
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            match &i.op {
                Op::SetProp(o, k, _) => {
                    if let Some(o) = obj(*o) {
                        add(o, k.clone(), false, false);
                    }
                }
                Op::SetElem(o, k, _) => {
                    if let (Some(o), Some(k)) = (obj(*o), cstr(*k)) {
                        add(o, k, false, false);
                    }
                }
                Op::CallMethod(r, m, args, _) if matches!(defs.get(r), Some(Op::Global(n)) if n == "Object" || n == "Reflect") => {
                    let Some(o) = args.first().and_then(|&t| obj(t)) else { continue };
                    match m.as_str() {
                        "defineProperty" => {
                            if let Some(k) = args.get(1).and_then(|&k| cstr(k)) {
                                let acc = !args.get(2).is_some_and(|&d| data(d));
                                add(o, k, true, acc);
                            }
                        }
                        "defineProperties" => {
                            if let Some(Op::NewObj(ks, vs)) = args.get(1).and_then(|k| defs.get(k)) {
                                for (k, &d) in ks.iter().zip(vs) {
                                    add(o.clone(), k.clone(), true, !data(d));
                                }
                            }
                        }
                        // `Object.assign(X.prototype, { k: v, ... })`: [[Set]]s of those keys
                        "assign" => {
                            for &a in &args[1..] {
                                if let Some(Op::NewObj(ks, _)) = defs.get(&a) {
                                    for k in ks {
                                        add(o.clone(), k.clone(), false, false);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

impl G<'_> {
    /// opt seal: a write with a key the solve does not know, or a defining built-in, reached an unknown receiver: on a
    /// sealed built-in it can only have written a key of the exception table (`acc`: maybe as an accessor)
    pub(super) fn seal_any(&mut self, acc: bool) {
        let ks: Vec<String> = self.seal_keys.all.iter().cloned().collect();
        for k in ks {
            self.seal_write(&k, acc);
        }
        if acc && !self.seal_keys.acc.is_empty() {
            self.flow(NK::Inh(INH_ACC), &AV::top());
        }
    }
    /// opt seal: the facts of the keys of the exception table and the whitelist are void from the start (the run time lets any
    /// write of such a key through, wherever it comes from: a defining built-in read as a value, a computed key)
    pub(super) fn seal_init(&mut self) {
        if self.opts.seal {
            self.seal_any(true);
        }
    }
    /// opt seal: key `k` may have been written to a sealed built-in (only the facts the table lets change)
    pub(super) fn seal_write(&mut self, k: &str, acc: bool) {
        if !self.seal_keys.all.contains(k) {
            return;
        }
        let ki = self.key(k);
        self.flow(NK::Inh(ki | INH_G_BIT), &AV::top());
        if self.seal_keys.proto.contains(k) {
            self.flow(NK::Inh(ki), &AV::top());
            if num_text(k) {
                self.flow(NK::Inh(INH_NUM), &AV::top());
            }
        }
        if acc && self.seal_keys.acc.contains(k) {
            self.flow(NK::Inh(ki | INH_ACC_BIT), &AV::top());
        }
    }
    /// opt `seal`: a fact `NK::Inh(ki)` the solve still records (the others hold: the run time stops the writes that would
    /// change them): those of the keys of the exception table and the whitelist (as an accessor / read-only: the table's
    /// definitions that may make one), any global name defined (`INH_GLOBAL`: the global object is not sealed), some key
    /// defined as an accessor when the table may have made one; and the keys written somewhere unknown (`INH_TW_BIT`)
    pub(super) fn seal_keeps(&self, ki: u32) -> bool {
        match ki {
            INH_GLOBAL => true,
            INH_DEF_TA | INH_TW_OBJ | INH_TA_PROTO => true,
            INH_ACC => !self.seal_keys.acc.is_empty(),
            INH_NUM => self.seal_keys.proto.iter().any(|k| num_text(k)),
            _ if ki >= INH_GALL || ki & INH_GOBJ_BIT != 0 => false,
            // (a key written where the solve does not know the object, or assigned on a class: a fact about the program's
            // own classes (`cstatic`), which no seal protects)
            _ if ki & (INH_TW_BIT | INH_DEF_BIT) != 0 => true,
            _ => {
                let base = ki & !(INH_ACC_BIT | INH_G_BIT);
                let set = if ki & INH_ACC_BIT != 0 {
                    &self.seal_keys.acc
                } else if ki & INH_G_BIT != 0 {
                    &self.seal_keys.all
                } else {
                    &self.seal_keys.proto
                };
                self.keys.get(base as usize).is_some_and(|k| set.contains(k))
            }
        }
    }
}
