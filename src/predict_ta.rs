//! Typed arrays in the solve: `new Uint32Array(...)` is an instance site of its class whose elements are known from the class
//! alone. Whoever writes an element, the write converts the value, so this holds for an array unknown code has too (a site
//! that escaped); keys that are numbers never reach the prototype chain (ECMA-262 10.4.5 [[Get]]).
//!
//! The classes are the ones of lib/node/internal/bytes.ts: a class whose constructor makes its object with the native
//! `__tsn2_ta_new(new.target, ek, ...)`, ek a constant. Their constructors return that object and do not call super(), so a
//! changed [[Prototype]] of the class does not change what `new` makes.
use super::*;

/// the elements' values by element kind (rt/tsn2_bytes.h TSN2_EK_*); None: no elements (DataView)
fn elem_of(ek: f64) -> Option<AV> {
    let mut r = dv_elem_av(ek as i64)?;
    r.join(&AV::prim(P_UNDEF)); // past the end
    Some(r)
}

/// DataView read value by element kind (0..=10): throws RangeError past the end, never undefined.
pub(super) fn dv_elem_av(ek: i64) -> Option<AV> {
    Some(match ek {
        0 => AV::num(Range::new(-128.0, 127.0)),
        1 | 2 => AV::num(Range::new(0.0, 255.0)),
        3 => AV::num(Range::new(-32768.0, 32767.0)),
        4 => AV::num(Range::new(0.0, 65535.0)),
        5 => AV::num(Range::I32),
        6 => AV::num(Range::U32),
        7 | 8 => AV::num(Range::ANY),
        9 | 10 => AV::prim(P_BIG),
        _ => return None,
    })
}

/// The element kind of every object `a` may be (beside undefined / null): they are all typed arrays of that kind, not BigInts'
pub(super) fn kind(g: &G, a: &AV) -> Option<u32> {
    if a.top || a.prim & !(P_UNDEF | P_NULL) != 0 {
        return None;
    }
    let ek = *g.cls.ta_kind.get(a.objs.first()?)?;
    (ek <= 8 && a.objs.iter().all(|s| g.cls.ta_kind.get(s) == Some(&ek))).then_some(ek)
}

/// The host copies into an ordinary built-in view before entering JS.
/// Like `new` in user code, this site summarizes all instances of the
/// class, including retained copies. Match the constructor too: Buffer
/// shares Uint8Array's element kind but has a different prototype.
pub(super) fn embed_view(g: &G, ty: crate::embed_sig::Ty) -> AV {
    let mut sites = g.cls.ta_fresh.iter().filter_map(|(c, &s)| {
        let (ctor, _) = g.cls.class[c];
        let ek = *g.cls.ta_kind.get(&s)?;
        let &(name, view) = crate::embed_sig::VIEWS.get(ek as usize)?;
        (view == ty && g.funcs[ctor as usize].name == name).then_some(s)
    });
    match (sites.next(), sites.next()) {
        (Some(s), None) => AV::site(s),
        _ => AV::top(),
    }
}

/// The native call that makes the object, in the constructor of a typed array or DataView class: its element kind
fn ta_new(f: &mir::Func) -> Option<(ValId, f64)> {
    let mut it = f.blocks.iter().flat_map(|b| b.insts.iter());
    let def = |v: ValId| f.blocks.iter().flat_map(|b| b.insts.iter()).find(|i| i.dst == v).map(|i| &i.op);
    it.find_map(|i| match &i.op {
        Op::Native(n, xs) if (n == "__tsn2_ta_new" || n == "__tsn2_ta_view") && matches!(def(*xs.first()?), Some(Op::NewTarget)) => match def(*xs.get(1)?) {
            Some(Op::Const(Const::Num(ek))) => Some((i.dst, *ek)),
            _ => None,
        },
        _ => None,
    })
}

/// Setup: the instance sites of typed array and DataView classes (→ their elements, their kind) and the instructions that make them (→ the site)
pub(super) fn find(funcs: &[mir::Func], sites: &mut Vec<SiteKind>, cls: &mut class::Tab) {
    for (c, (ct, _)) in cls.class.clone() {
        if let Some((dst, ek)) = ta_new(&funcs[ct as usize]) {
            let s = cls.inst_of[&c];
            if let Some(e) = elem_of(ek) {
                let fresh = sites.len() as u32;
                sites.push(SiteKind::Obj(None, Vec::new()));
                cls.inst.insert(fresh);
                cls.ta_ctors.insert(c);
                cls.ta_fresh.insert(c, fresh);
                cls.ta_elems.insert(s, e.clone());
                cls.ta_elems.insert(fresh, e);
                cls.ta_kind.insert(s, ek as u32);
                cls.ta_kind.insert(fresh, ek as u32);
                cls.ta_made.insert((ct, dst), s);
            } else if ek as i64 == 11 {
                let fresh = sites.len() as u32;
                sites.push(SiteKind::Obj(None, Vec::new()));
                cls.inst.insert(fresh);
                cls.ta_ctors.insert(c);
                cls.ta_fresh.insert(c, fresh);
                cls.dv_sites.insert(s);
                cls.dv_sites.insert(fresh);
                cls.ta_made.insert((ct, dst), s);
            }
        }
    }
}
