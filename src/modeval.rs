//! Static modules (docs/design-v2-ir.md §10.2): a module's top level evaluated at build time.
//!
//! The evaluator runs on the MIR of a module's init function with a build-time heap. It knows only operations whose
//! semantics are trivial (constants, the function object of a module-level declaration, reads and writes of the module's
//! own bindings, reads of other static modules' bindings that nothing ever writes again). Anything else — a call, an
//! allocation it does not model yet, a branch, an operation that may throw — and the module as a whole is not static
//! (no prefix evaluation). Giving up is always correct: the module then runs at startup as before.
//!
//! A static module has no init call at startup: its bindings start with their values. Values that are build-time
//! constants (numbers, booleans, undefined, null) are C initializers of the module variables (.data); strings, BigInts
//! and function objects are still made by the runtime at startup, before any module init (one store each: the
//! replacement point for the static string / function-object representation of §10.3 when it lands).
//!
//! A cyclic module may publish a pure image only when no other code can use a written binding or its
//! initialization flag by the end of that module's turn. A function can run as early as the first init that
//! names it, including through other functions. Keep the existing restriction on non-lexical bindings.
//! Strict mode pins the whole cycle. See tools/fv/prefix.md for the assumptions behind the early-use check.
//!
//! What is never static: the entry module; modules whose init some function calls directly (CommonJS loads, `require()` / `import()` of an ES module graph, guarded inits);
//! top-level-await modules.
//!
//! Pure function of the program's MIR and the init order (§0.1 invariant 3): no global state; the result does not depend
//! on the order of `funcs` (only on `inits`, the evaluation order).
use super::hir::{BinOp, DeclId, UnOp};
use super::lir::LTy;
use super::mir::{self, ClassOp, Const, Op, Term};
use super::hir::MethodKind;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};

/// A value of the build-time heap.
#[derive(Clone, Debug, PartialEq)]
pub enum SVal {
    Num(f64),
    Bool(bool),
    Undef,
    Null,
    Str(String),
    /// decimal digits (with a leading - for negative values)
    BigInt(String),
    /// the function object of a module-level function declaration (MIR FuncObj: one per declaration)
    Func(DeclId),
    /// a closure made by an init: (function, the init, the MakeClosure's value, the cells it captures: values of NewCell
    /// in the same init) — each evaluation of a MakeClosure is a new object, so the site is part of its identity
    Closure(DeclId, DeclId, u32, Vec<u32>),
    /// a variable cell made by an init (NewCell's value); its contents are Image::cells[(init, value)]
    Cell(DeclId, u32),
    /// an object literal made by an init (NewObj's value): Image::objs[(init, value)]
    Obj(DeclId, u32),
    /// an array literal made by an init (NewArr's value): Image::arrs[(init, value)]
    Arr(DeclId, u32),
    /// `C.prototype` of a class (the closure value of its constructor) made by an init: only a class operation's target
    Proto(DeclId, u32),
}

/// A static object literal: its keys (distinct, in order) and values.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjImg {
    pub keys: Vec<String>,
    pub vals: Vec<SVal>,
    /// the shape the predictions gave the literal's site (LIR then makes it with that class and capacity:
    /// lir_opt.rs NewLit), so the static object is laid out the same way; None: tsn2_new_obj's class
    pub shape: Option<super::predict::Shape>,
}

/// How the init's LIR makes a literal (from the predictions; the static image must be the same object)
pub enum Lit {
    /// object literal with this shape (IPred::NewLit)
    Shape(super::predict::Shape),
    /// array literal of numbers in double storage (IPred::NewArrF64)
    ArrF64,
    /// a static method definition that pins its key (predict.rs `cstatic`, FuncPred::pins): left to the init at startup
    Pin,
}

/// The predictions' literal specialization of instruction `dst` of function `f`.
pub type LitOf<'a> = &'a dyn Fn(DeclId, u32) -> Option<Lit>;

/// The modules of import cycles (the init functions) and what decides whether they may be static.
#[derive(Default)]
pub struct Cycles {
    /// inits that must run (exposed siblings, cycles in strict mode, all when TSN_V2_STATIC=0)
    pub pinned: FxHashSet<DeclId>,
    /// modules of a cycle that may be static under deviation D1
    pub cyclic: FxHashSet<DeclId>,
    /// the program's lexical module bindings (hir::Module::lexical)
    pub lexical: FxHashSet<DeclId>,
}

/// The static modules of a program and their bindings' values.
#[derive(Clone, Debug, Default)]
pub struct Image {
    /// the init functions of the static modules (not called at startup)
    pub inits: FxHashSet<DeclId>,
    /// the module variables they set, with their values (a static module's variables not in here start undefined)
    pub vars: BTreeMap<DeclId, SVal>,
    /// the final contents of the cells the static inits made, by (init, NewCell's value)
    pub cells: BTreeMap<(DeclId, u32), SVal>,
    /// the object and array literals the static inits made, by (init, NewObj / NewArr's value)
    pub objs: BTreeMap<(DeclId, u32), ObjImg>,
    pub arrs: BTreeMap<(DeclId, u32), Vec<SVal>>,
    /// arrays the init made in double storage (IPred::NewArrF64)
    pub arrs_f64: BTreeSet<(DeclId, u32)>,
    /// the class operations of each static init, in evaluation order (replayed at startup by the runtime's entries)
    pub class_ops: BTreeMap<DeclId, Vec<(ClassOp, Vec<SVal>)>>,
    /// the module variables each static init sets
    pub by_init: BTreeMap<DeclId, Vec<DeclId>>,
    /// why the other module inits are not static: the first operation evaluation stopped at → count (statistics only)
    pub why: BTreeMap<String, usize>,
    /// the same per init (statistics only: tools/pi/v2-modinit.sh)
    pub why_init: BTreeMap<DeclId, String>,
}

impl Image {
    pub fn is_static(&self, init: DeclId) -> bool {
        self.inits.contains(&init)
    }
    /// The C initializer of module variable `d` of C type `t` when its value is a build-time constant.
    pub fn c_init(&self, d: DeclId, t: LTy) -> Option<String> {
        c_const(self.vars.get(&d)?, t)
    }
    /// Module variables whose static value the runtime makes at startup (strings, BigInts, function objects).
    pub fn startup(&self) -> impl Iterator<Item = (DeclId, &SVal)> {
        self.vars.iter().filter(|(_, v)| needs_startup(v)).map(|(d, v)| (*d, v))
    }
}

/// a build-time constant as the C initializer of a variable of representation `t` (None: made at startup, or no fit)
pub fn c_const(v: &SVal, t: LTy) -> Option<String> {
        Some(match (t, v) {
            (LTy::V, SVal::Num(n)) => format!("0x{:016x}ull", if n.is_nan() { 0x7FF8000000000000u64 } else { n.to_bits() }),
            (LTy::V, SVal::Bool(b)) => (if *b { "TSN2_TRUE" } else { "TSN2_FALSE" }).into(),
            (LTy::V, SVal::Undef) => "TSN2_UNDEF".into(),
            (LTy::V, SVal::Null) => "TSN2_NULL".into(),
            // an address constant (a link-time relocation, none at startup without PIE)
            (LTy::V, SVal::Obj(i, n)) => format!("((uint64_t)(uintptr_t)&{}.hc + (TSN2_OBJ << 48))", obj_name(*i, *n)),
            (LTy::F64, SVal::Num(n)) => c_double(*n),
            (LTy::I32 | LTy::I64, SVal::Num(n)) => format!("{}", *n as i64),
            (LTy::Bool, SVal::Bool(b)) => (if *b { "1" } else { "0" }).into(),
            _ => return None,
        })
}

/// a value the runtime makes at startup (strings, BigInts, function objects)
pub fn needs_startup(v: &SVal) -> bool {
    matches!(v, SVal::Str(_) | SVal::BigInt(_) | SVal::Func(_) | SVal::Closure(..) | SVal::Arr(..))
}

/// the C name of a static object literal (emit_c_static.rs)
pub fn obj_name(init: DeclId, n: u32) -> String {
    format!("so_{:016x}_{n}", init.0)
}

/// a double as a C constant expression with the same value
pub fn c_double(n: f64) -> String {
    if n.is_nan() {
        "__builtin_nan(\"\")".into()
    } else if n.is_infinite() {
        (if n > 0.0 { "__builtin_inf()" } else { "(-__builtin_inf())" }).into()
    } else {
        // Rust's {:e} is the shortest representation that reads back as the same double (C's strtod rounds correctly)
        format!("{n:e}")
    }
}

/// Evaluate the module inits `inits` (in evaluation order; the last one is the entry) of the program `funcs`.
/// `owner`: the module of each function and module variable; `cycles`: the modules of import cycles;
/// `typed`: module variables kept unboxed, with their C representation (a static value must fit it).
pub fn evaluate(funcs: &[mir::Func], inits: &[DeclId], owner: &FxHashMap<DeclId, usize>, cycles: &Cycles, typed: &BTreeMap<DeclId, LTy>, lit: LitOf) -> Image {
    let byid: FxHashMap<DeclId, u32> = funcs.iter().enumerate().map(|(i, f)| (f.id, i as u32)).collect();
    // inits some function calls (CommonJS load, require / import() of an ES module graph): they run where called
    let mut called: FxHashSet<DeclId> = FxHashSet::default();
    // module variables written outside their own module's init: a read elsewhere cannot be folded
    let mut mutable: FxHashSet<DeclId> = FxHashSet::default();
    let init_set: FxHashSet<DeclId> = inits.iter().copied().collect();
    // The final MIR can differ from prediction's input. Reuse its traversal on this graph, with all
    // initializers still present. Bound an unknown entry point by zero, even if it looks unreachable.
    let first = (!cycles.cyclic.is_empty()).then(|| crate::predict::first_named(funcs, &byid, inits));
    let mut used: FxHashMap<DeclId, u32> = FxHashMap::default();
    for (index, f) in funcs.iter().enumerate() {
        let at = first.as_ref().map_or(0, |v| v[index]);
        let at = if at == u32::MAX { 0 } else { at };
        let mut observe = |d: DeclId| {
            let time = used.entry(d).or_insert(at);
            *time = (*time).min(at);
        };
        for i in f.blocks.iter().flat_map(|b| b.insts.iter()) {
            if let Op::LoadModVar(d) | Op::StoreModVar(d, _) = &i.op
                && !(init_set.contains(&f.id) && owner.get(&f.id) == owner.get(d))
            {
                observe(*d);
            }
            match &i.op {
                Op::CallDirect(d, _) | Op::FuncObj(d) | Op::MakeClosure(d, _) if init_set.contains(d) => {
                    called.insert(*d);
                }
                Op::EvalMods(steps) => {
                    for s in steps {
                        if init_set.contains(&s.func) {
                            called.insert(s.func);
                        }
                        observe(s.flag);
                        mutable.insert(s.flag);
                    }
                }
                Op::StoreModVar(d, _) if !(init_set.contains(&f.id) && owner.get(&f.id) == owner.get(d)) => {
                    mutable.insert(*d);
                }
                _ => {}
            }
        }
    }
    let mut img = Image::default();
    let n = inits.len();
    for (k, &init) in inits.iter().enumerate() {
        let skip = if k + 1 == n {
            "(entry module)"
        } else if cycles.pinned.contains(&init) {
            "(runtime initialization required)"
        } else if called.contains(&init) {
            "(init called from code: CommonJS load, require / import() of an ES module graph)"
        } else {
            ""
        };
        if !skip.is_empty() {
            *img.why.entry(skip.into()).or_default() += 1;
            img.why_init.insert(init, skip.into());
            continue;
        }
        let Some(&index) = byid.get(&init) else { continue };
        let f = &funcs[index as usize];
        let mut r = eval_init(f, owner, &img, &mutable, typed, lit);
        if cycles.cyclic.contains(&init)
            && let Ok((vals, _)) = &r
            && vals.iter().any(|(d, v)| *v != SVal::Undef && !cycles.lexical.contains(d) && used.contains_key(d))
        {
            r = Err("(import cycle: a binding that is not lexical)".into());
        }
        // This also covers a store of undefined. Moving it before an earlier write could undo the reset.
        if cycles.cyclic.contains(&init)
            && let Ok((vals, _)) = &r
            && vals.keys().any(|d| used.get(d).is_some_and(|&at| at as usize <= k))
        {
            r = Err("(import cycle: possible early observation)".into());
        }
        match r {
            Ok((vals, heap)) => {
                img.inits.insert(init);
                img.by_init.insert(init, vals.keys().copied().collect());
                img.vars.extend(vals);
                img.cells.extend(heap.cells.into_iter().map(|(k, v)| ((init, k), v)));
                img.objs.extend(heap.objs.into_iter().map(|(k, v)| ((init, k), v)));
                img.arrs.extend(heap.arrs.into_iter().map(|(k, v)| ((init, k), v)));
                img.arrs_f64.extend(heap.arrs_f64.into_iter().map(|k| (init, k)));
                if !heap.class_ops.is_empty() {
                    img.class_ops.insert(init, heap.class_ops);
                }
            }
            Err(why) => {
                img.why_init.insert(init, why.clone());
                *img.why.entry(why).or_default() += 1;
            }
        }
    }
    img
}

/// One init function: the values it leaves in its module's variables, or Err(the first operation it cannot evaluate).
fn eval_init(f: &mir::Func, owner: &FxHashMap<DeclId, usize>, img: &Image, mutable: &FxHashSet<DeclId>, typed: &BTreeMap<DeclId, LTy>, lit: LitOf) -> Result<(BTreeMap<DeclId, SVal>, Heap), String> {
    if f.gk != super::hir::GenKind::None {
        return Err("top-level await".into());
    }
    let me = owner.get(&f.id).ok_or("no module")?;
    let mut vals: Vec<Option<SVal>> = vec![None; f.tys.len()];
    let mut vars: BTreeMap<DeclId, SVal> = BTreeMap::new();
    let mut heap = Heap::default();
    let mut b = 0usize;
    let mut steps = 0usize;
    loop {
        let blk = f.blocks.get(b).ok_or("bad block")?;
        for i in &blk.insts {
            let v = step(&i.op, f.id, i.dst, *me, &vals, &mut vars, &mut heap, owner, img, mutable, typed, lit).ok_or_else(|| match &i.op {
                Op::LoadModVar(d) if owner.get(d) != Some(me) => (if mutable.contains(d) {
                    "LoadModVar (another module's binding some function writes)"
                } else {
                    match img.vars.get(d) {
                        None => "LoadModVar (a binding of a module that is not static)",
                        Some(SVal::Closure(..)) => "LoadModVar (another module's closure)",
                        Some(_) => "LoadModVar (another module's object / array)",
                    }
                })
                .to_string(),
                Op::LoadModVar(d) if mutable.contains(d) => "LoadModVar (own binding with possible earlier write)".into(),
                op => op_name(op),
            })?;
            if let Some(slot) = vals.get_mut(i.dst as usize) {
                *slot = Some(v);
            }
        }
        let (t, args) = match &blk.term {
            Term::Return(_) => break,
            Term::Jump(t, args) => (*t, args),
            Term::Branch(c, t, ta, e, ea) => match vals.get(*c as usize).cloned().flatten() {
                Some(SVal::Bool(true)) => (*t, ta),
                Some(SVal::Bool(false)) => (*e, ea),
                _ => return Err("Branch".into()),
            },
            Term::Throw(..) => return Err("Throw".into()),
            _ => return Err("suspend".into()),
        };
        let tb = f.blocks.get(t as usize).ok_or("bad block")?;
        if tb.params.len() != args.len() {
            return Err("bad jump".into());
        }
        let a: Vec<Option<SVal>> = args.iter().map(|&x| vals.get(x as usize).cloned().flatten()).collect();
        for (&p, x) in tb.params.iter().zip(a) {
            *vals.get_mut(p as usize).ok_or("bad value")? = Some(x.ok_or("block argument")?);
        }
        b = t as usize;
        steps += 1;
        if steps > f.blocks.len() {
            return Err("loop".into());
        }
    }
    Ok((vars, heap))
}

/// One init's build-time heap: its cells, object and array literals, by the value that made them.
#[derive(Default)]
struct Heap {
    cells: BTreeMap<u32, SVal>,
    objs: BTreeMap<u32, ObjImg>,
    arrs: BTreeMap<u32, Vec<SVal>>,
    arrs_f64: BTreeSet<u32>,
    class_ops: Vec<(ClassOp, Vec<SVal>)>,
    /// the constructor closures (by value) MakeClass made classes
    classes: FxHashSet<u32>,
}

/// a value that may be stored (a cell or a class's prototype is only an operand here)
fn storable(v: &SVal) -> bool {
    !matches!(v, SVal::Cell(..) | SVal::Proto(..))
}

/// Is the value of one of these kinds (a type check that passes)?
fn sval_in(v: &SVal, tf: u8) -> bool {
    use super::predict::{P_BOOL, P_NULL, P_NUM, P_STR, P_UNDEF};
    let k = match v {
        SVal::Num(_) => P_NUM,
        SVal::Str(_) => P_STR,
        SVal::Bool(_) => P_BOOL,
        SVal::Undef => P_UNDEF,
        SVal::Null => P_NULL,
        _ => 0,
    };
    k & tf != 0
}

/// the operation's name (the reason a module is not static: TSN_V2_STATS=static)
fn op_name(op: &Op) -> String {
    let d = format!("{op:?}");
    let n = d.split(['(', ' ', '{']).next().unwrap_or("").to_string();
    match op {
        Op::Unary(u, _) => format!("{n}({u:?})"),
        Op::Bin(b, ..) => format!("{n}({b:?})"),
        Op::LoadModVar(_) => "LoadModVar (own unboxed binding before it is set)".into(),
        Op::StoreModVar(..) => "StoreModVar (another module's binding, or a value not fitting its representation)".into(),
        Op::Class(c, _) => format!("Class({})", format!("{c:?}").split(['(', ' ', '{']).next().unwrap_or("")),
        Op::Native(name, _) => format!("Native({name})"),
        Op::Global(name) => format!("Global({name})"),
        _ => n,
    }
}

/// One operation of a module init on build-time values; None when it is not statically evaluable.
#[allow(clippy::too_many_arguments)]
fn step(op: &Op, init: DeclId, dst: u32, me: usize, vals: &[Option<SVal>], vars: &mut BTreeMap<DeclId, SVal>, heap: &mut Heap, owner: &FxHashMap<DeclId, usize>, img: &Image, mutable: &FxHashSet<DeclId>, typed: &BTreeMap<DeclId, LTy>, lit: LitOf) -> Option<SVal> {
    let val = |x: &u32| vals.get(*x as usize).and_then(|v| v.as_ref());
    Some(match op {
        Op::Const(c) => match c {
            Const::Num(x) => SVal::Num(*x),
            Const::BigInt(s) => SVal::BigInt(s.clone()),
            Const::Str(s) => SVal::Str(s.clone()),
            Const::Bool(x) => SVal::Bool(*x),
            Const::Undef => SVal::Undef,
            Const::Null => SVal::Null,
        },
        Op::FuncObj(d) => SVal::Func(*d),
        Op::MakeClosure(d, cs) => {
            let mut ids = Vec::with_capacity(cs.len());
            for c in cs {
                match val(c)? {
                    SVal::Cell(i, n) if *i == init => ids.push(*n),
                    _ => return None,
                }
            }
            SVal::Closure(*d, init, dst, ids)
        }
        Op::NewCell(x) => {
            let v = val(x)?.clone();
            if !storable(&v) {
                return None;
            }
            heap.cells.insert(dst, v);
            SVal::Cell(init, dst)
        }
        // an object literal of at most 32 distinct names (tsn2_new_obj's inline path: one class, in key order); a name
        // that is an array index gives up (the runtime's key order for those is not modelled here)
        Op::NewObj(keys, xs) => {
            let mut seen = FxHashSet::default();
            if keys.len() > 32 || !keys.iter().all(|k| seen.insert(k.as_str()) && !is_index(k)) {
                return None;
            }
            let vs: Vec<SVal> = xs.iter().map(|x| val(x).cloned()).collect::<Option<_>>()?;
            if !vs.iter().all(storable) {
                return None;
            }
            let shape = match lit(init, dst) {
                // (the shape's keys are the literal's: every key has its slot, within the capacity)
                Some(Lit::Shape(sh)) if keys.iter().all(|k| sh.keys.contains(k)) && sh.keys.len() <= sh.cap as usize && sh.cap <= 32 => Some(sh),
                Some(_) => return None,
                None => None,
            };
            heap.objs.insert(dst, ObjImg { keys: keys.clone(), vals: vs, shape });
            SVal::Obj(init, dst)
        }
        Op::NewArr(xs) => {
            let vs: Vec<SVal> = xs.iter().map(|x| val(x).cloned()).collect::<Option<_>>()?;
            if !vs.iter().all(storable) {
                return None;
            }
            match lit(init, dst) {
                Some(Lit::ArrF64) if vs.iter().all(|v| matches!(v, SVal::Num(_))) => {
                    heap.arrs_f64.insert(dst);
                }
                None => {}
                Some(_) => return None,
            }
            heap.arrs.insert(dst, vs);
            SVal::Arr(init, dst)
        }
        // an own data property of this init's object literal (nothing can have changed it: writes are not evaluated)
        Op::GetProp(o, k) => match val(o)? {
            SVal::Obj(i, n) if *i == init => {
                let ob = heap.objs.get(n)?;
                ob.vals.get(ob.keys.iter().position(|x| x == k)?)?.clone()
            }
            SVal::Arr(i, n) if *i == init && k == "length" => SVal::Num(heap.arrs.get(n)?.len() as f64),
            SVal::Closure(_, i, n, _) if *i == init && k == "prototype" && heap.classes.contains(n) => SVal::Proto(init, *n),
            _ => return None,
        },
        Op::Class(_, _) if matches!(lit(init, dst), Some(Lit::Pin)) => return None,
        Op::Class(cop, xs) => {
            let a: Vec<SVal> = xs.iter().map(|x| val(x).cloned()).collect::<Option<_>>()?;
            let class_of = |v: &SVal, heap: &Heap| matches!(v, SVal::Closure(_, i, n, _) if *i == init && heap.classes.contains(n));
            let r = match (cop, a.as_slice()) {
                // the constructor is a closure of this init; a parent is a class this init made (never throws then)
                (ClassOp::MakeClass { derived: false }, [SVal::Closure(_, i, n, _)]) if *i == init && !heap.classes.contains(n) => {
                    heap.classes.insert(*n);
                    a[0].clone()
                }
                (ClassOp::MakeClass { derived: true }, [SVal::Closure(_, i, n, _), p]) if *i == init && !heap.classes.contains(n) && class_of(p, heap) => {
                    heap.classes.insert(*n);
                    a[0].clone()
                }
                // methods / accessors under a constant name, on the class or its prototype (never throws there: a fresh
                // class has no non-configurable own key but `prototype`, and `name` / `length` are left out)
                (ClassOp::DefineMethod { kind, .. }, [t, SVal::Str(k), SVal::Closure(_, i, ..)])
                    if *i == init && (class_of(t, heap) || matches!(t, SVal::Proto(j, n) if *j == init && heap.classes.contains(n))) && !matches!(k.as_str(), "prototype" | "name" | "length") && matches!(kind, MethodKind::Method | MethodKind::Getter | MethodKind::Setter) =>
                {
                    SVal::Undef
                }
                // a static field with an evaluated value
                (ClassOp::DefineField, [t, SVal::Str(k), v]) if class_of(t, heap) && storable(v) && !matches!(k.as_str(), "prototype" | "name" | "length") => SVal::Undef,
                _ => return None,
            };
            heap.class_ops.push((*cop, a));
            r
        }
        Op::LoadCell(c) => match val(c)? {
            SVal::Cell(_, n) => heap.cells.get(n)?.clone(),
            _ => return None,
        },
        Op::StoreCell(c, x) => {
            let v = val(x)?.clone();
            match (val(c)?, &v) {
                (_, v) if !storable(v) => return None,
                (SVal::Cell(_, n), _) => {
                    heap.cells.insert(*n, v);
                }
                _ => return None,
            }
            SVal::Undef
        }
        Op::Unary(op, x) => unary(*op, val(x)?)?,
        // (debug builds check at run time)
        Op::TypeChk(x, c) if matches!(c.kind, super::types::Kind::Assume | super::types::Kind::Hint) => val(x)?.clone(),
        Op::TypeChk(x, c) if !c.mode.debug() => val(x).filter(|v| sval_in(v, c.tf))?.clone(),
        Op::Bin(op, a, c) => binary(*op, val(a)?, val(c)?)?,
        Op::Truthy(x) => SVal::Bool(truthy(val(x)?)?),
        Op::ToNum(x) => match val(x)? {
            SVal::Num(n) => SVal::Num(*n),
            _ => return None,
        },
        Op::IsNullish(x) => SVal::Bool(matches!(val(x)?, SVal::Undef | SVal::Null)),
        Op::StoreModVar(d, x) => {
            // another module's binding: an effect outside the module
            if owner.get(d) != Some(&me) {
                return None;
            }
            let x = val(x)?.clone();
            if !storable(&x) {
                return None;
            }
            if let Some(&t) = typed.get(d)
                && !fits(t, &x)
            {
                return None;
            }
            vars.insert(*d, x);
            SVal::Undef
        }
        Op::LoadModVar(d) => {
            if owner.get(d) == Some(&me) {
                // Before the first local store, an earlier callback might already have written the slot.
                // Such a slot may never appear in the finished image (e.g. `var x; const y = x`).
                // An unboxed variable can start as zero, so it too must stay dynamic here.
                match vars.get(d) {
                    Some(v) => v.clone(),
                    None if !typed.contains_key(d) && !mutable.contains(d) => SVal::Undef,
                    None => return None,
                }
            } else if !mutable.contains(d) {
                // (a closure is made at startup by its own module's unit: another module's copy would be another object)
                img.vars.get(d).filter(|v| !matches!(v, SVal::Closure(..) | SVal::Obj(..) | SVal::Arr(..)))?.clone()
            } else {
                return None;
            }
        }
        _ => return None,
    })
}

// ---- primitive folding: only operations whose JS result is plainly the Rust one (numbers are IEEE doubles in both);
// anything that would need ToPrimitive / ToNumber of a non-number, BigInt arithmetic or a string conversion of a
// number gives up ----

fn truthy(v: &SVal) -> Option<bool> {
    Some(match v {
        SVal::Num(n) => !(*n == 0.0 || n.is_nan()),
        SVal::Bool(b) => *b,
        SVal::Undef | SVal::Null => false,
        SVal::Str(s) => !s.is_empty(),
        SVal::BigInt(d) => d != "0",
        SVal::Func(_) | SVal::Closure(..) | SVal::Obj(..) | SVal::Arr(..) => true,
        SVal::Cell(..) | SVal::Proto(..) => return None,
    })
}

/// ToInt32 of a number (ECMA-262 7.1.6)
fn to_int32(n: f64) -> i32 {
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    let m = n.trunc().rem_euclid(4294967296.0);
    m as u32 as i32
}

fn unary(op: UnOp, v: &SVal) -> Option<SVal> {
    Some(match (op, v) {
        (UnOp::Neg, SVal::Num(n)) => SVal::Num(-n),
        (UnOp::Plus, SVal::Num(n)) => SVal::Num(*n),
        (UnOp::BitNot, SVal::Num(n)) => SVal::Num(!to_int32(*n) as f64),
        (UnOp::Not, v) => SVal::Bool(!truthy(v)?),
        (UnOp::Typeof, v) => SVal::Str(
            match v {
                SVal::Num(_) => "number",
                SVal::Bool(_) => "boolean",
                SVal::Undef => "undefined",
                SVal::Null => "object",
                SVal::Str(_) => "string",
                SVal::BigInt(_) => "bigint",
                SVal::Func(_) | SVal::Closure(..) => "function",
                SVal::Obj(..) | SVal::Arr(..) => "object",
                SVal::Cell(..) | SVal::Proto(..) => return None,
            }
            .into(),
        ),
        _ => return None,
    })
}

/// strict equality of two build-time values (function objects: the same declaration is the same object)
fn strict_eq(a: &SVal, b: &SVal) -> bool {
    match (a, b) {
        (SVal::Num(x), SVal::Num(y)) => x == y,
        _ => a == b,
    }
}

/// a canonical array index ("0", "17"; not "01", not 2^32 - 1 or more)
fn is_index(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) && (k == "0" || !k.starts_with('0')) && k.parse::<u64>().is_ok_and(|n| n < 4294967295)
}

/// x ** y for an integer x and a small non-negative integer y whose result is an exactly representable integer
fn int_pow(x: f64, y: f64) -> Option<f64> {
    if x.fract() != 0.0 || x.abs() > 9.0e15 || y.fract() != 0.0 || !(0.0..=64.0).contains(&y) || (x == 0.0 && x.is_sign_negative()) {
        return None;
    }
    let mut r: f64 = 1.0;
    for _ in 0..y as u32 {
        r *= x;
        if r.abs() > 9.0e15 {
            return None;
        }
    }
    Some(r)
}

fn binary(op: BinOp, a: &SVal, b: &SVal) -> Option<SVal> {
    if let (SVal::Num(x), SVal::Num(y)) = (a, b) {
        let (x, y) = (*x, *y);
        return Some(match op {
            BinOp::Add => SVal::Num(x + y),
            BinOp::Sub => SVal::Num(x - y),
            BinOp::Mul => SVal::Num(x * y),
            BinOp::Div => SVal::Num(x / y),
            BinOp::Mod => SVal::Num(x % y),
            // only when the result is exact (V8's pow and the C library's may differ in the last bit otherwise)
            BinOp::Exp => SVal::Num(int_pow(x, y)?),
            BinOp::Lt => SVal::Bool(x < y),
            BinOp::Le => SVal::Bool(x <= y),
            BinOp::Gt => SVal::Bool(x > y),
            BinOp::Ge => SVal::Bool(x >= y),
            BinOp::StrictEq | BinOp::LooseEq => SVal::Bool(x == y),
            BinOp::StrictNe | BinOp::LooseNe => SVal::Bool(x != y),
            BinOp::BitAnd => SVal::Num((to_int32(x) & to_int32(y)) as f64),
            BinOp::BitOr => SVal::Num((to_int32(x) | to_int32(y)) as f64),
            BinOp::BitXor => SVal::Num((to_int32(x) ^ to_int32(y)) as f64),
            BinOp::Shl => SVal::Num(to_int32(x).wrapping_shl(to_int32(y) as u32 & 31) as f64),
            BinOp::Shr => SVal::Num((to_int32(x) >> (to_int32(y) as u32 & 31)) as f64),
            BinOp::UShr => SVal::Num(((to_int32(x) as u32) >> (to_int32(y) as u32 & 31)) as f64),
            _ => return None,
        });
    }
    Some(match (op, a, b) {
        (BinOp::Add, SVal::Str(x), SVal::Str(y)) => SVal::Str(format!("{x}{y}")),
        // (a lone surrogate is stored as its 3-byte WTF-8 form: the same UTF-16 string can have two byte forms)
        (BinOp::StrictEq | BinOp::StrictNe, SVal::Str(x), _) | (BinOp::StrictEq | BinOp::StrictNe, _, SVal::Str(x)) if x.as_bytes().contains(&0xED) => return None,
        (BinOp::StrictEq, a, b) => SVal::Bool(strict_eq(a, b)),
        (BinOp::StrictNe, a, b) => SVal::Bool(!strict_eq(a, b)),
        _ => return None,
    })
}

/// an unboxed module variable of representation `t` can start with `v`
fn fits(t: LTy, v: &SVal) -> bool {
    match (t, v) {
        (LTy::V, _) => true,
        (LTy::F64, SVal::Num(_)) => true,
        (LTy::I32, SVal::Num(n)) => n.fract() == 0.0 && *n >= i32::MIN as f64 && *n <= i32::MAX as f64 && !(*n == 0.0 && n.is_sign_negative()),
        (LTy::I64, SVal::Num(n)) => n.fract() == 0.0 && n.abs() < 9.0e15 && !(*n == 0.0 && n.is_sign_negative()),
        (LTy::Bool, SVal::Bool(_)) => true,
        _ => false,
    }
}

/// Counts for TSN_V2_STATS / reports: (static modules, module inits).
pub fn stats(img: &Image, inits: &[DeclId]) -> (usize, usize) {
    (inits.iter().filter(|i| img.is_static(**i)).count(), inits.len())
}
