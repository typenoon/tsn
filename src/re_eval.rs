//! The patterns a program builds when its modules start (REPORT-v2pi §54, item 3): `new RegExp(<text>)` whose text is put
//! together at module init (marked: `edit(/…name…/).replace("name", other).getRegex()`), predicted by running the module
//! inits on a small build-time heap. The result is a list of (pattern, flags) only: such a pattern gets a matcher in the
//! program (regex_c.rs) which the runtime finds by the pattern's text when the program — which still builds every pattern
//! itself, as before — makes the RegExp. A text the program never builds costs its matcher's code and nothing else, a text
//! that was not predicted runs on the engine as before: nothing here has to be right, and nothing is proven.
//!
//! So the evaluation is best effort: strings, numbers, booleans, object and array literals, closures over variable
//! cells, module variables, RegExp objects as (source, flags), string concatenation, typeof / equality, calls of
//! functions and closures of the program, and the String / Array / Object methods pattern builders use (replace with a
//! string or a regular expression pattern — matched here by a small backtracking matcher over regex_parse.rs's tree —
//! join, map, concat, …). Everything else is unknown; at a branch on an unknown value the evaluation goes on where the two
//! ways meet again (what lies between is skipped); a step budget ends the whole evaluation.
use super::hir::{BinOp, DeclId, MethodKind, Prim, UnOp};
use super::mir::{self, ClassOp, Const, Op, Term};
use super::regex_parse::{self as rp, Node};
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

#[derive(Clone, Debug)]
enum V {
    Undef,
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    /// an object of the heap
    Obj(usize),
    Cell(usize),
    /// a function of the program and the cells / values it captured
    Clo(DeclId, Rc<Vec<V>>),
    /// a global by name (RegExp, Object, …)
    Glob(Rc<str>),
    Unk,
}

enum H {
    Plain(Vec<(String, V)>),
    Arr(Vec<V>),
    /// (source, flags)
    Re(Rc<str>, Rc<str>),
    /// an iterator over an array of the heap: (array, next position, the value of the last step)
    Iter(usize, usize, V),
}

struct Ev<'a> {
    funcs: FxHashMap<DeclId, &'a mir::Func>,
    heap: Vec<H>,
    cells: Vec<V>,
    mods: FxHashMap<DeclId, V>,
    steps: u64,
    /// `steps` when the last new pattern was met: the evaluation ends IDLE steps after it (a program that works in its
    /// module init — most do — would otherwise use the whole budget on every build)
    last_new: u64,
    /// bytes of the long strings instructions made or walked, and of array copies
    big: u64,
    depth: u32,
    out: Vec<(String, String)>,
    seen: FxHashSet<(String, String)>,
    /// per function: each block's immediate post-dominator (`join`)
    joins: FxHashMap<DeclId, Vec<Option<usize>>>,
    /// the properties of function values (a class's `prototype` and statics): (function, its captures' address) → the
    /// heap object holding them; `pins` keeps those captures alive, so an address names one closure
    fprops: FxHashMap<(DeclId, usize), usize>,
    pins: Vec<Rc<Vec<V>>>,
    /// private names made so far
    privs: u32,
    /// TSN_V2_DUMP=rxpred: what was not modelled (kind → times met)
    misses: Option<FxHashMap<String, u32>>,
}

/// Keys no program can write: an object's prototype, a getter of name k (GETTER + k), private names (PRIV + number).
const PROTO: &str = "\0proto";
const GETTER: &str = "\0get ";
const PRIV: &str = "\0priv ";

/// The evaluation's budget: instructions in all, and instructions without a new pattern (half of it before the first).
const STEPS: u64 = 2_000_000;
const IDLE: u64 = 500_000;

fn s(x: &str) -> V {
    V::Str(x.into())
}

fn truthy(v: &V) -> Option<bool> {
    Some(match v {
        V::Undef | V::Null => false,
        V::Bool(b) => *b,
        V::Num(n) => *n != 0.0 && !n.is_nan(),
        V::Str(x) => !x.is_empty(),
        V::Obj(_) | V::Clo(..) | V::Glob(_) => true,
        V::Cell(_) | V::Unk => return None,
    })
}

fn num_str(n: f64) -> Option<String> {
    (n == n.trunc() && n.abs() < 1e15).then(|| format!("{}", n as i64))
}

fn units(x: &str) -> Vec<u16> {
    x.encode_utf16().collect()
}

impl<'a> Ev<'a> {
    fn miss(&mut self, what: impl FnOnce() -> String) -> V {
        if let Some(m) = &mut self.misses {
            *m.entry(what()).or_insert(0) += 1;
        }
        V::Unk
    }

    /// Work on a long string counts by its length (its `length` and its methods walk it here).
    fn charge(&mut self, o: &V) {
        if let V::Str(x) = o
            && x.len() > 1024
        {
            self.big += x.len() as u64;
        }
    }

    fn alloc(&mut self, h: H) -> V {
        self.heap.push(h);
        V::Obj(self.heap.len() - 1)
    }

    fn tostr(&self, v: &V) -> Option<Rc<str>> {
        self.tostr_d(v, 0)
    }

    /// (`depth`: arrays inside arrays — one may hold itself)
    fn tostr_d(&self, v: &V, depth: u32) -> Option<Rc<str>> {
        if depth > 8 {
            return None;
        }
        Some(match v {
            V::Str(x) => x.clone(),
            V::Num(n) => num_str(*n)?.into(),
            V::Bool(b) => (if *b { "true" } else { "false" }).into(),
            V::Undef => "undefined".into(),
            V::Null => "null".into(),
            V::Obj(i) => match &self.heap[*i] {
                H::Re(src, fl) => format!("/{src}/{fl}").into(),
                H::Arr(xs) => {
                    let mut o = String::new();
                    for (n, x) in xs.iter().enumerate() {
                        if n > 0 {
                            o.push(',');
                        }
                        if !matches!(x, V::Undef | V::Null) {
                            o.push_str(&self.tostr_d(x, depth + 1)?);
                        }
                        if o.len() > 1 << 20 {
                            return None;
                        }
                    }
                    o.into()
                }
                H::Plain(_) | H::Iter(..) => return None,
            },
            _ => return None,
        })
    }

    /// One step of an array iterator: its next value, None at the end.
    fn iter_next(&mut self, it: &V) -> Option<Option<V>> {
        let V::Obj(i) = it else { return None };
        let H::Iter(a, pos, _) = &self.heap[*i] else { return None };
        let (a, pos) = (*a, *pos);
        let H::Arr(xs) = &self.heap[a] else { return None };
        let v = xs.get(pos).cloned();
        if let H::Iter(_, p, cur) = &mut self.heap[*i] {
            *p = pos + 1;
            *cur = v.clone().unwrap_or(V::Undef);
        }
        Some(v)
    }

    /// The object holding the properties of a function value (made when `create`).
    fn fobj(&mut self, f: &V, create: bool) -> Option<usize> {
        let V::Clo(d, env) = f else { return None };
        let key = (*d, if env.is_empty() { 0 } else { Rc::as_ptr(env) as usize });
        if let Some(i) = self.fprops.get(&key) {
            return Some(*i);
        }
        if !create {
            return None;
        }
        self.pins.push(env.clone());
        let V::Obj(i) = self.alloc(H::Plain(Vec::new())) else { return None };
        self.fprops.insert(key, i);
        Some(i)
    }

    /// Property `k` of an object of the program's own making, along its prototypes (PROTO); None: it has none.
    fn find(&self, o: &V, k: &str) -> Option<V> {
        let mut at = match o {
            V::Obj(i) => *i,
            V::Clo(d, env) => *self.fprops.get(&(*d, if env.is_empty() { 0 } else { Rc::as_ptr(env) as usize }))?,
            _ => return None,
        };
        for _ in 0..16 {
            let H::Plain(ps) = &self.heap[at] else { return None };
            if let Some(p) = ps.iter().find(|p| p.0 == k) {
                return Some(p.1.clone());
            }
            match ps.iter().find(|p| p.0 == PROTO) {
                Some((_, V::Obj(n))) => at = *n,
                _ => return None,
            }
        }
        None
    }

    /// `o.k` as the program reads it: an own or inherited property, a getter (run), else `get`.
    fn getv(&mut self, o: &V, k: &str) -> V {
        if matches!(o, V::Clo(..)) || matches!(o, V::Obj(i) if matches!(self.heap[*i], H::Plain(_))) {
            if let Some(v) = self.find(o, k) {
                return v;
            }
            if let Some(g) = self.find(o, &format!("{GETTER}{k}")) {
                return self.call_v(&g, o.clone(), &[]);
            }
            return if matches!(o, V::Clo(..)) { V::Unk } else { V::Undef };
        }
        self.get(o, k)
    }

    fn get(&self, o: &V, k: &str) -> V {
        match o {
            V::Obj(i) => match &self.heap[*i] {
                H::Plain(_) => self.find(o, k).unwrap_or(V::Undef),
                H::Arr(xs) => match k {
                    "length" => V::Num(xs.len() as f64),
                    _ => k.parse::<usize>().ok().map(|n| xs.get(n).cloned().unwrap_or(V::Undef)).unwrap_or(V::Unk),
                },
                H::Re(src, fl) => match k {
                    "source" => V::Str(if src.is_empty() { "(?:)".into() } else { src.clone() }),
                    "flags" => V::Str(fl.clone()),
                    "global" => V::Bool(fl.contains('g')),
                    "ignoreCase" => V::Bool(fl.contains('i')),
                    "multiline" => V::Bool(fl.contains('m')),
                    "unicode" => V::Bool(fl.contains('u')),
                    "sticky" => V::Bool(fl.contains('y')),
                    "lastIndex" => V::Num(0.0),
                    _ => V::Unk,
                },
                H::Iter(..) => V::Unk,
            },
            V::Str(x) => match k {
                "length" => V::Num(x.encode_utf16().count() as f64),
                _ => V::Unk,
            },
            _ => V::Unk,
        }
    }

    fn set(&mut self, o: &V, k: &str, v: V) {
        let i = match o {
            V::Obj(i) => *i,
            V::Clo(..) => match self.fobj(o, true) {
                Some(i) => i,
                None => return,
            },
            _ => return,
        };
        match &mut self.heap[i] {
            H::Plain(ps) => match ps.iter_mut().find(|p| p.0 == k) {
                Some(p) => p.1 = v,
                None => ps.push((k.to_string(), v)),
            },
            H::Arr(xs) => {
                if k == "length" {
                    if let V::Num(n) = v
                        && n >= 0.0
                        && n == n.trunc()
                        && (n as usize) <= xs.len()
                    {
                        xs.truncate(n as usize);
                    }
                } else if let Ok(n) = k.parse::<usize>()
                    && n <= xs.len()
                    && n < 1 << 16
                {
                    if n == xs.len() {
                        xs.push(v);
                    } else {
                        xs[n] = v;
                    }
                }
            }
            H::Re(..) | H::Iter(..) => {}
        }
    }

    fn key(&self, k: &V) -> Option<String> {
        match k {
            V::Str(x) => Some(x.to_string()),
            V::Num(n) => num_str(*n),
            _ => None,
        }
    }

    fn eq(&self, a: &V, b: &V, loose: bool) -> Option<bool> {
        Some(match (a, b) {
            (V::Unk | V::Cell(_), _) | (_, V::Unk | V::Cell(_)) => return None,
            (V::Undef, V::Undef) | (V::Null, V::Null) => true,
            (V::Undef, V::Null) | (V::Null, V::Undef) => loose,
            (V::Bool(x), V::Bool(y)) => x == y,
            (V::Num(x), V::Num(y)) => x == y,
            (V::Str(x), V::Str(y)) => x == y,
            (V::Obj(x), V::Obj(y)) => x == y,
            (V::Glob(x), V::Glob(y)) => x == y,
            (V::Clo(..), V::Clo(..)) => return None,
            // (loose equality of different kinds converts: not modelled, except against null / undefined)
            (V::Undef | V::Null, _) | (_, V::Undef | V::Null) => false,
            _ if loose => return None,
            _ => false,
        })
    }

    fn bin(&self, op: BinOp, a: &V, b: &V) -> V {
        let ob = |x: Option<bool>| x.map(V::Bool).unwrap_or(V::Unk);
        match op {
            BinOp::StrictEq => ob(self.eq(a, b, false)),
            BinOp::StrictNe => ob(self.eq(a, b, false).map(|x| !x)),
            BinOp::LooseEq => ob(self.eq(a, b, true)),
            BinOp::LooseNe => ob(self.eq(a, b, true).map(|x| !x)),
            BinOp::Add => match (a, b) {
                (V::Num(x), V::Num(y)) => V::Num(x + y),
                (V::Str(_), _) | (_, V::Str(_)) => match (self.tostr(a), self.tostr(b)) {
                    (Some(x), Some(y)) if x.len() + y.len() < 1 << 20 => V::Str(format!("{x}{y}").into()),
                    _ => V::Unk,
                },
                _ => V::Unk,
            },
            _ => match (a, b) {
                (V::Num(x), V::Num(y)) => match op {
                    BinOp::Sub => V::Num(x - y),
                    BinOp::Mul => V::Num(x * y),
                    BinOp::Lt => V::Bool(x < y),
                    BinOp::Le => V::Bool(x <= y),
                    BinOp::Gt => V::Bool(x > y),
                    BinOp::Ge => V::Bool(x >= y),
                    _ => V::Unk,
                },
                _ => V::Unk,
            },
        }
    }

    fn new_regexp(&mut self, args: &[V]) -> V {
        let (src, fl0) = match args.first() {
            Some(V::Str(x)) => (x.clone(), None),
            Some(V::Obj(i)) => match &self.heap[*i] {
                H::Re(src, fl) => (src.clone(), Some(fl.clone())),
                _ => return V::Unk,
            },
            _ => return V::Unk,
        };
        let fl: Rc<str> = match args.get(1) {
            Some(V::Str(x)) => x.clone(),
            None | Some(V::Undef) => fl0.unwrap_or_else(|| "".into()),
            _ => return V::Unk,
        };
        if src.len() < 1 << 14 && fl.len() <= 8 && self.seen.insert((src.to_string(), fl.to_string())) {
            self.out.push((src.to_string(), fl.to_string()));
            self.last_new = self.steps;
        }
        self.alloc(H::Re(src, fl))
    }

    fn call_v(&mut self, f: &V, this: V, args: &[V]) -> V {
        match f {
            V::Clo(d, env) => self.call(*d, this, args, &env.clone()),
            _ => V::Unk,
        }
    }

    fn method(&mut self, o: V, k: &str, args: &[V]) -> V {
        let kind = match &o {
            V::Obj(i) => match &self.heap[*i] {
                H::Plain(_) => "object",
                H::Arr(_) => "array",
                H::Re(..) => "regexp",
                H::Iter(..) => "iterator",
            },
            V::Str(_) => "string",
            V::Glob(g) => &**g,
            V::Unk | V::Cell(_) => "",
            _ => "value",
        }
        .to_string();
        let r = self.method1(o, k, args);
        if matches!(r, V::Unk) && !kind.is_empty() && self.misses.is_some() {
            return self.miss(|| format!("method {kind}.{k}"));
        }
        r
    }

    fn method1(&mut self, o: V, k: &str, args: &[V]) -> V {
        let a0 = args.first().cloned().unwrap_or(V::Undef);
        match &o {
            V::Obj(i) => {
                let i = *i;
                match &self.heap[i] {
                    H::Plain(_) => match self.find(&o, k) {
                        Some(f) => self.call_v(&f, o, args),
                        None => V::Unk,
                    },
                    H::Arr(_) if k == "push" => {
                        if let H::Arr(ys) = &mut self.heap[i] {
                            ys.extend(args.iter().cloned());
                            return V::Num(ys.len() as f64);
                        }
                        V::Unk
                    }
                    H::Arr(xs) => {
                        if !matches!(k, "join" | "map" | "filter" | "forEach" | "concat" | "slice") {
                            return V::Unk;
                        }
                        // (a copy: the callbacks may change the array)
                        let xs = xs.clone();
                        self.big += 16 * xs.len() as u64;
                        match k {
                            "join" => {
                                let sep: Rc<str> = match &a0 {
                                    V::Undef => ",".into(),
                                    x => match self.tostr(x) {
                                        Some(t) => t,
                                        None => return V::Unk,
                                    },
                                };
                                let mut out = String::new();
                                for (n, x) in xs.iter().enumerate() {
                                    if n > 0 {
                                        out.push_str(&sep);
                                    }
                                    if !matches!(x, V::Undef | V::Null) {
                                        match self.tostr(x) {
                                            Some(t) => out.push_str(&t),
                                            None => return V::Unk,
                                        }
                                    }
                                    if out.len() > 1 << 20 {
                                        return V::Unk;
                                    }
                                }
                                V::Str(out.into())
                            }
                            "map" => {
                                let mut out = Vec::with_capacity(xs.len());
                                for (n, x) in xs.iter().enumerate() {
                                    out.push(self.call_v(&a0, V::Undef, &[x.clone(), V::Num(n as f64), o.clone()]));
                                }
                                self.alloc(H::Arr(out))
                            }
                            "filter" => {
                                let mut out = Vec::new();
                                for (n, x) in xs.iter().enumerate() {
                                    match truthy(&self.call_v(&a0, V::Undef, &[x.clone(), V::Num(n as f64), o.clone()])) {
                                        Some(true) => out.push(x.clone()),
                                        Some(false) => {}
                                        None => return V::Unk,
                                    }
                                }
                                self.alloc(H::Arr(out))
                            }
                            "forEach" => {
                                for (n, x) in xs.iter().enumerate() {
                                    self.call_v(&a0, V::Undef, &[x.clone(), V::Num(n as f64), o.clone()]);
                                }
                                V::Undef
                            }
                            "concat" => {
                                let mut out = xs;
                                for a in args {
                                    match a {
                                        V::Obj(j) => match &self.heap[*j] {
                                            H::Arr(ys) => out.extend(ys.iter().cloned()),
                                            _ => out.push(a.clone()),
                                        },
                                        _ => out.push(a.clone()),
                                    }
                                }
                                self.alloc(H::Arr(out))
                            }
                            "slice" if args.is_empty() => self.alloc(H::Arr(xs)),
                            _ => V::Unk,
                        }
                    }
                    H::Re(src, fl) => match k {
                        "toString" => V::Str(format!("/{src}/{fl}").into()),
                        // (exec: only "no match" is answered — the result array is not modelled)
                        "test" | "exec" if !fl.contains('g') && !fl.contains('y') => match self.tostr(&a0).and_then(|x| re_test(src, fl, &x)) {
                            Some(true) if k == "test" => V::Bool(true),
                            Some(false) => {
                                if k == "test" {
                                    V::Bool(false)
                                } else {
                                    V::Null
                                }
                            }
                            _ => V::Unk,
                        },
                        _ => V::Unk,
                    },
                    H::Iter(..) => V::Unk,
                }
            }
            V::Str(x) => {
                let x = x.clone();
                match k {
                    "replace" | "replaceAll" => {
                        let Some(V::Str(rep)) = args.get(1) else { return V::Unk };
                        match &a0 {
                            V::Str(p) => {
                                let (xu, pu) = (units(&x), units(p));
                                let mut out: Vec<u16> = Vec::new();
                                let (mut at, mut found) = (0usize, false);
                                while at <= xu.len() {
                                    let Some(n) = (at..=xu.len().saturating_sub(pu.len())).find(|&n| xu[n..].starts_with(&pu)).filter(|_| pu.len() <= xu.len()) else { break };
                                    out.extend_from_slice(&xu[at..n]);
                                    subst(&mut out, &xu, &[(n as i32, (n + pu.len()) as i32)], &units(rep));
                                    at = n + pu.len();
                                    found = true;
                                    if k == "replace" || out.len() > 1 << 20 {
                                        break;
                                    }
                                    if pu.is_empty() {
                                        if at < xu.len() {
                                            out.push(xu[at]);
                                        }
                                        at += 1;
                                    }
                                }
                                if !found {
                                    return V::Str(x);
                                }
                                if at < xu.len() {
                                    out.extend_from_slice(&xu[at..]);
                                }
                                String::from_utf16(&out).map(|t| V::Str(t.into())).unwrap_or(V::Unk)
                            }
                            V::Obj(j) => match &self.heap[*j] {
                                H::Re(src, fl) if fl.contains('g') || k == "replace" => match re_replace(src, fl, &x, rep) {
                                    Some(t) => V::Str(t.into()),
                                    None => V::Unk,
                                },
                                _ => V::Unk,
                            },
                            _ => V::Unk,
                        }
                    }
                    "concat" => {
                        let mut out = x.to_string();
                        for a in args {
                            match self.tostr(a) {
                                Some(t) => out.push_str(&t),
                                None => return V::Unk,
                            }
                        }
                        V::Str(out.into())
                    }
                    "toString" | "valueOf" => V::Str(x),
                    "trim" => s(x.trim()),
                    "toLowerCase" if x.is_ascii() => s(&x.to_ascii_lowercase()),
                    "toUpperCase" if x.is_ascii() => s(&x.to_ascii_uppercase()),
                    "repeat" => match &a0 {
                        V::Num(n) if *n >= 0.0 && *n == n.trunc() && (*n as usize).saturating_mul(x.len()) < 1 << 16 => s(&x.repeat(*n as usize)),
                        _ => V::Unk,
                    },
                    "split" => match &a0 {
                        V::Str(sep) if !sep.is_empty() && args.len() == 1 => {
                            let parts: Vec<V> = x.split(&**sep).map(s).collect();
                            self.alloc(H::Arr(parts))
                        }
                        _ => V::Unk,
                    },
                    "includes" | "startsWith" | "endsWith" => match &a0 {
                        V::Str(p) if args.len() == 1 => V::Bool(match k {
                            "includes" => x.contains(&**p),
                            "startsWith" => x.starts_with(&**p),
                            _ => x.ends_with(&**p),
                        }),
                        _ => V::Unk,
                    },
                    "slice" | "substring" if x.is_ascii() => {
                        let n = x.len() as f64;
                        let idx = |v: Option<&V>, d: f64| match v {
                            None | Some(V::Undef) => Some(d),
                            Some(V::Num(a)) if *a == a.trunc() => Some(if *a < 0.0 { if k == "slice" { (n + a).max(0.0) } else { 0.0 } } else { a.min(n) }),
                            _ => None,
                        };
                        match (idx(args.first(), 0.0), idx(args.get(1), n)) {
                            (Some(a), Some(b)) => {
                                let (a, b) = if k == "substring" && a > b { (b, a) } else { (a, b) };
                                s(if a < b { &x[a as usize..b as usize] } else { "" })
                            }
                            _ => V::Unk,
                        }
                    }
                    _ => V::Unk,
                }
            }
            V::Clo(..) => match self.find(&o, k) {
                Some(f) => self.call_v(&f, o, args),
                None if k == "call" => self.call_v(&o, a0, &args[1.min(args.len())..]),
                None => V::Unk,
            },
            V::Glob(g) => match (&**g, k) {
                ("Object", "assign") => {
                    for a in &args[1.min(args.len())..] {
                        self.copy_props(&a0, a);
                    }
                    a0
                }
                ("Object", "freeze" | "seal") => a0,
                ("Object", "keys" | "values" | "entries") => match &a0 {
                    V::Obj(j) => match &self.heap[*j] {
                        H::Plain(ps) => {
                            let ps = ps.clone();
                            let mut out = Vec::new();
                            for (n, v) in ps.into_iter().filter(|p| !p.0.starts_with('\0')) {
                                out.push(match k {
                                    "keys" => s(&n),
                                    "values" => v,
                                    _ => {
                                        let key = s(&n);
                                        self.alloc(H::Arr(vec![key, v]))
                                    }
                                });
                            }
                            self.alloc(H::Arr(out))
                        }
                        _ => V::Unk,
                    },
                    _ => V::Unk,
                },
                ("Array", "isArray") => match &a0 {
                    V::Obj(j) => V::Bool(matches!(self.heap[*j], H::Arr(_))),
                    V::Unk | V::Cell(_) => V::Unk,
                    _ => V::Bool(false),
                },
                ("String", "raw") => V::Unk,
                _ => V::Unk,
            },
            _ => V::Unk,
        }
    }

    fn copy_props(&mut self, target: &V, source: &V) {
        let V::Obj(j) = source else { return };
        let ps = match &self.heap[*j] {
            H::Plain(ps) => ps.clone(),
            _ => return,
        };
        for (k, v) in ps.into_iter().filter(|p| !p.0.starts_with('\0')) {
            self.set(target, &k, v);
        }
    }

    /// The immediate post-dominator of block `b` of `f`: where the ways out of it meet again (None: at the function's end).
    fn join(&mut self, f: &mir::Func, b: usize) -> Option<usize> {
        if !self.joins.contains_key(&f.id) {
            let n = f.blocks.len();
            let w = (n + 1).div_ceil(64); // (one bit more than blocks: "every bit set" is never a real set)
            let succs: Vec<Vec<usize>> = f.blocks.iter().map(|x| mir::edges(x).iter().map(|e| e.0 as usize).filter(|&t| t < n).collect()).collect();
            // pd[x]: the blocks on every way from x to a return (x itself included). A block that throws out of the function
            // is on no such way (every bit stays set: it takes nothing from the blocks before it).
            let ret = |x: usize| matches!(f.blocks[x].term, Term::Return(_));
            let mut pd: Vec<Vec<u64>> = (0..n)
                .map(|x| {
                    let mut v = vec![if ret(x) { 0 } else { !0u64 }; w];
                    v[x / 64] |= 1 << (x % 64);
                    v
                })
                .collect();
            let mut changed = n <= 20_000;
            let mut rounds = 0;
            while changed && rounds < 200 {
                changed = false;
                rounds += 1;
                for x in (0..n).rev() {
                    if succs[x].is_empty() {
                        continue;
                    }
                    let mut v = vec![!0u64; w];
                    for &t in &succs[x] {
                        for (a, c) in v.iter_mut().zip(&pd[t]) {
                            *a &= *c;
                        }
                    }
                    v[x / 64] |= 1 << (x % 64);
                    if v != pd[x] {
                        pd[x] = v;
                        changed = true;
                    }
                }
            }
            let count = |v: &Vec<u64>| v.iter().map(|x| x.count_ones() as usize).sum::<usize>();
            let has = |v: &Vec<u64>, x: usize| v[x / 64] >> (x % 64) & 1 == 1;
            let js: Vec<Option<usize>> = (0..n)
                .map(|x| {
                    if changed || count(&pd[x]) > n {
                        return None; // (not converged, or a block no way leaves: every bit still set)
                    }
                    let strict = count(&pd[x]) - 1;
                    (0..n).find(|&y| y != x && has(&pd[x], y) && count(&pd[y]) == strict)
                })
                .collect();
            self.joins.insert(f.id, js);
        }
        self.joins[&f.id].get(b).copied().flatten()
    }

    fn call(&mut self, d: DeclId, this: V, args: &[V], env: &[V]) -> V {
        let Some(f) = self.funcs.get(&d).copied() else { return V::Unk };
        if self.depth >= 40 || self.steps == 0 {
            return V::Unk;
        }
        self.depth += 1;
        let mut vals = vec![V::Unk; f.tys.len()];
        let mut b = 0usize;
        let r = 'run: loop {
            let blk = &f.blocks[b];
            for i in &blk.insts {
                if self.steps == 0 {
                    break 'run V::Unk;
                }
                self.steps -= 1;
                if self.last_new - self.steps > if self.out.is_empty() { IDLE / 2 } else { IDLE } {
                    self.steps = 0;
                }
                let v = self.op(f, &vals, &i.op, &this, args, env);
                // (memory: the long strings made, and the objects — a build must not grow with what the program would do)
                if let V::Str(x) = &v
                    && x.len() > 4096
                {
                    self.big += x.len() as u64;
                }
                if self.big > 64 << 20 || self.heap.len() > 1 << 20 {
                    self.steps = 0;
                }
                if let Some(slot) = vals.get_mut(i.dst as usize) {
                    *slot = v;
                }
            }
            let (t, a) = match &blk.term {
                Term::Jump(t, a) => (t, a),
                Term::Branch(c, t, ta, e, ea) => match vals.get(*c as usize).and_then(truthy) {
                    Some(true) => (t, ta),
                    Some(false) => (e, ea),
                    // an unknown condition: on at the block where both ways meet again (its parameters and whatever the
                    // skipped blocks define unknown, their stores not done); none: the function's result is unknown
                    None => match self.join(f, b) {
                        Some(j) => {
                            for p in &f.blocks[j].params {
                                if let Some(slot) = vals.get_mut(*p as usize) {
                                    *slot = V::Unk;
                                }
                            }
                            b = j;
                            continue;
                        }
                        None => break self.miss(|| format!("an unknown branch nothing follows, in {}", f.name)),
                    },
                },
                Term::Return(v) => break vals.get(*v as usize).cloned().unwrap_or(V::Unk),
                Term::Throw(..) => break self.miss(|| format!("throw in {}", f.name)),
                _ => break V::Unk,
            };
            let xs: Vec<V> = a.iter().map(|&x| vals.get(x as usize).cloned().unwrap_or(V::Unk)).collect();
            b = *t as usize;
            if b >= f.blocks.len() {
                break V::Unk;
            }
            for (p, x) in f.blocks[b].params.iter().zip(xs) {
                if let Some(slot) = vals.get_mut(*p as usize) {
                    *slot = x;
                }
            }
        };
        self.depth -= 1;
        r
    }

    fn op(&mut self, f: &mir::Func, vals: &[V], op: &Op, this: &V, args: &[V], env: &[V]) -> V {
        let g = |v: &u32| vals.get(*v as usize).cloned().unwrap_or(V::Unk);
        let gs = |vs: &[u32]| vs.iter().map(|v| vals.get(*v as usize).cloned().unwrap_or(V::Unk)).collect::<Vec<V>>();
        match op {
            Op::Const(c) => match c {
                Const::Num(n) => V::Num(*n),
                // This optional predictor operates on ordinary Rust strings.
                // Leave cooked escape sequences to the runtime matcher.
                Const::Str(x) if tsrs_core::stringutil::js_string_wire_len(x) != x.len() => V::Unk,
                Const::Str(x) => s(x),
                Const::Bool(b) => V::Bool(*b),
                Const::Undef => V::Undef,
                Const::Null => V::Null,
                Const::BigInt(_) => V::Unk,
            },
            Op::Param(n) => {
                let n = *n as usize;
                if f.rest && n + 1 == f.nparams as usize {
                    let rest: Vec<V> = args.iter().skip(n).cloned().collect();
                    self.alloc(H::Arr(rest))
                } else {
                    args.get(n).cloned().unwrap_or(V::Undef)
                }
            }
            Op::TypeChk(v, _) => g(v),
            Op::Unary(UnOp::Typeof, v) => match g(v) {
                V::Undef => s("undefined"),
                V::Null | V::Obj(_) => s("object"),
                V::Bool(_) => s("boolean"),
                V::Num(_) => s("number"),
                V::Str(_) => s("string"),
                V::Clo(..) => s("function"),
                V::Glob(n) if matches!(&*n, "RegExp" | "Object" | "String" | "Array" | "Number" | "Boolean" | "Symbol" | "Map" | "Set" | "Error" | "Function" | "Date" | "Promise") => s("function"),
                _ => V::Unk,
            },
            Op::Unary(UnOp::Not, v) => truthy(&g(v)).map(|b| V::Bool(!b)).unwrap_or(V::Unk),
            Op::Unary(UnOp::Neg, v) => match g(v) {
                V::Num(n) => V::Num(-n),
                _ => V::Unk,
            },
            Op::Unary(UnOp::Plus | UnOp::ToNumeric, v) | Op::ToNum(v) => match g(v) {
                V::Num(n) => V::Num(n),
                _ => V::Unk,
            },
            Op::Unary(UnOp::Inc, v) => match g(v) {
                V::Num(n) => V::Num(n + 1.0),
                _ => V::Unk,
            },
            Op::Unary(UnOp::Dec, v) => match g(v) {
                V::Num(n) => V::Num(n - 1.0),
                _ => V::Unk,
            },
            Op::Bin(o, a, b) => self.bin(*o, &g(a), &g(b)),
            Op::Truthy(v) => truthy(&g(v)).map(V::Bool).unwrap_or(V::Unk),
            Op::ToStr(v) => self.tostr(&g(v)).map(V::Str).unwrap_or(V::Unk),
            Op::IsNullish(v) => match g(v) {
                V::Undef | V::Null => V::Bool(true),
                V::Unk | V::Cell(_) => V::Unk,
                _ => V::Bool(false),
            },
            Op::LoadModVar(d) => self.mods.get(d).cloned().unwrap_or(V::Unk),
            Op::StoreModVar(d, v) => {
                self.mods.insert(*d, g(v));
                V::Undef
            }
            Op::CallDirect(d, a) => self.call(*d, V::Undef, &gs(a), &[]),
            Op::NewObj(keys, vs) => {
                let ps = keys.iter().cloned().zip(gs(vs)).collect();
                self.alloc(H::Plain(ps))
            }
            Op::GetProp(o, k) => {
                let o = g(o);
                self.charge(&o);
                self.getv(&o, k)
            }
            Op::GetElem(o, k) => match self.key(&g(k)) {
                Some(k) => self.getv(&g(o), &k),
                None => V::Unk,
            },
            Op::SetProp(o, k, v) => {
                self.set(&g(o), k, g(v));
                V::Undef
            }
            Op::SetElem(o, k, v) => {
                if let Some(k) = self.key(&g(k)) {
                    self.set(&g(o), &k, g(v));
                }
                V::Undef
            }
            Op::NewCell(v) => {
                self.cells.push(g(v));
                V::Cell(self.cells.len() - 1)
            }
            Op::LoadCell(c) => match g(c) {
                V::Cell(i) => self.cells[i].clone(),
                _ => V::Unk,
            },
            Op::StoreCell(c, v) => {
                if let V::Cell(i) = g(c) {
                    self.cells[i] = g(v);
                }
                V::Undef
            }
            Op::EnvCell(i) | Op::EnvVal(i) => env.get(*i as usize).cloned().unwrap_or(V::Unk),
            Op::MakeClosure(d, caps) => V::Clo(*d, Rc::new(gs(caps))),
            Op::FuncObj(d) => V::Clo(*d, Rc::new(Vec::new())),
            Op::Call(c, t, a) => self.call_v(&g(c), g(t), &gs(a)),
            Op::Construct(c, a, ..) => match g(c) {
                V::Glob(n) if &*n == "RegExp" => self.new_regexp(&gs(a)),
                V::Glob(n) => self.miss(|| format!("new {n}")),
                // a class without a parent (MakeClass), or a function used as one
                f @ V::Clo(..) => {
                    let proto = match self.find(&f, "prototype") {
                        Some(p @ V::Obj(_)) => vec![(PROTO.to_string(), p)],
                        _ => Vec::new(),
                    };
                    let o = self.alloc(H::Plain(proto));
                    match self.call_v(&f, o.clone(), &gs(a)) {
                        r @ V::Obj(_) => r,
                        _ => o,
                    }
                }
                _ => V::Unk,
            },
            Op::CallMethod(o, k, a, _) => {
                let o = g(o);
                self.charge(&o);
                self.method(o, k, &gs(a))
            }
            Op::CallMethodElem(o, k, a, _) => match self.key(&g(k)) {
                Some(k) => self.method(g(o), &k, &gs(a)),
                None => V::Unk,
            },
            Op::NewArr(vs) => {
                let xs = gs(vs);
                self.alloc(H::Arr(xs))
            }
            Op::This => this.clone(),
            Op::Global(n) => match n.as_str() {
                "undefined" => V::Undef,
                _ => V::Glob(n.as_str().into()),
            },
            Op::RegExpLit(b, fl) => self.alloc(H::Re(b.as_str().into(), fl.as_str().into())),
            Op::Class(ClassOp::MakeClass { derived: false }, a) if a.len() == 1 => {
                let f = g(&a[0]);
                if matches!(f, V::Clo(..)) {
                    let proto = self.alloc(H::Plain(vec![("constructor".to_string(), f.clone())]));
                    self.set(&f, "prototype", proto);
                }
                f
            }
            Op::Class(ClassOp::DefineMethod { kind, .. }, a) if a.len() == 3 => {
                if let Some(k) = self.key(&g(&a[1])) {
                    match kind {
                        MethodKind::Method => self.set(&g(&a[0]), &k, g(&a[2])),
                        MethodKind::Getter => self.set(&g(&a[0]), &format!("{GETTER}{k}"), g(&a[2])),
                        MethodKind::Setter => {}
                    }
                }
                V::Undef
            }
            Op::Class(ClassOp::NewPrivateName, _) => {
                self.privs += 1;
                s(&format!("{PRIV}{}", self.privs))
            }
            Op::Class(ClassOp::PrivGet(_), a) if a.len() == 2 => match g(&a[1]) {
                V::Str(k) => self.find(&g(&a[0]), &k).unwrap_or(V::Unk),
                _ => V::Unk,
            },
            Op::Class(ClassOp::PrivSet(_) | ClassOp::PrivAdd { .. }, a) if a.len() == 3 => {
                if let V::Str(k) = g(&a[1]) {
                    self.set(&g(&a[0]), &k, g(&a[2]));
                }
                g(&a[2])
            }
            Op::Class(ClassOp::CheckThis, a) if a.len() == 1 => g(&a[0]),
            Op::Class(ClassOp::DefineField, a) if a.len() == 3 => {
                if let Some(k) = self.key(&g(&a[1])) {
                    self.set(&g(&a[0]), &k, g(&a[2]));
                }
                V::Undef
            }
            Op::Prim(Prim::CopyDataProperties, a) if a.len() == 3 => {
                let t = g(&a[0]);
                self.copy_props(&t, &g(&a[1]));
                t
            }
            Op::Prim(Prim::RequireObjectCoercible, a) if a.len() == 1 => g(&a[0]),
            // `[a, ...b, c]` after its first spread: the array so far, appended to
            Op::Prim(Prim::Append | Prim::AppendSpread, a) if a.len() == 2 => {
                let (acc, v) = (g(&a[0]), g(&a[1]));
                let V::Obj(i) = acc else { return V::Unk };
                let more: Vec<V> = match (op, &v) {
                    (Op::Prim(Prim::Append, _), _) => vec![v],
                    (_, V::Str(x)) => x.chars().map(|c| s(c.encode_utf8(&mut [0; 4]))).collect(),
                    (_, V::Obj(j)) => match &self.heap[*j] {
                        H::Arr(ys) => ys.clone(),
                        _ => return V::Unk,
                    },
                    _ => return V::Unk,
                };
                match &mut self.heap[i] {
                    H::Arr(xs) if xs.len() + more.len() < 1 << 16 => xs.extend(more),
                    _ => return V::Unk,
                }
                acc
            }
            // iteration of an array (for-of, array destructuring)
            Op::Prim(Prim::GetIterator, a) if a.len() == 1 => match g(&a[0]) {
                V::Obj(i) if matches!(self.heap[i], H::Arr(_)) => self.alloc(H::Iter(i, 0, V::Undef)),
                _ => V::Unk,
            },
            Op::Prim(Prim::IterStep, a) if a.len() == 1 => match self.iter_next(&g(&a[0])) {
                Some(v) => V::Bool(v.is_some()),
                None => V::Unk,
            },
            Op::Prim(Prim::IterValue, a) if a.len() == 1 => match g(&a[0]) {
                V::Obj(i) => match &self.heap[i] {
                    H::Iter(_, _, cur) => cur.clone(),
                    _ => V::Unk,
                },
                _ => V::Unk,
            },
            Op::Prim(Prim::IterSkip, a) if a.len() == 1 => match self.iter_next(&g(&a[0])) {
                Some(_) => V::Undef,
                None => V::Unk,
            },
            Op::Prim(Prim::IterNextOrUndef, a) if a.len() == 1 => match self.iter_next(&g(&a[0])) {
                Some(v) => v.unwrap_or(V::Undef),
                None => V::Unk,
            },
            Op::Prim(Prim::IterClose | Prim::IterCloseQuiet, _) => V::Undef,
            Op::LoadMethod(..) | Op::LoadMethodElem(..) | Op::CatchValue => V::Unk,
            _ => self.miss(|| {
                let t = format!("{op:?}");
                let mut w = t.split(['(', ' ', '{', ',']).filter(|x| !x.is_empty());
                match (w.next(), w.next()) {
                    (Some(a @ ("Prim" | "Class" | "Native" | "Unary")), Some(b)) => format!("op {a} {b}"),
                    (a, _) => format!("op {}", a.unwrap_or("?")),
                }
            }),
        }
    }
}

/// GetSubstitution (ES 22.1.3.19.1) of `rep` for the match `caps` (pairs of unit offsets, -1: no part) of `x`, appended to `out`.
fn subst(out: &mut Vec<u16>, x: &[u16], caps: &[(i32, i32)], rep: &[u16]) {
    let d = |c: u16| (c as u8 as char).to_digit(10).filter(|_| c < 128);
    let (m0, m1) = (caps[0].0 as usize, caps[0].1 as usize);
    let mut i = 0;
    while i < rep.len() {
        let c = rep[i];
        if c != b'$' as u16 || i + 1 >= rep.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let n = rep[i + 1];
        if n == b'$' as u16 {
            out.push(n);
            i += 2;
        } else if n == b'&' as u16 {
            out.extend_from_slice(&x[m0..m1]);
            i += 2;
        } else if n == b'`' as u16 {
            out.extend_from_slice(&x[..m0]);
            i += 2;
        } else if n == b'\'' as u16 {
            out.extend_from_slice(&x[m1..]);
            i += 2;
        } else if let Some(a) = d(n) {
            // two digits when that group exists, else one
            let two = rep.get(i + 2).and_then(|&c| d(c)).map(|b| a * 10 + b).filter(|&k| k >= 1 && (k as usize) < caps.len());
            let (k, len) = match two {
                Some(k) => (k, 3),
                None => (a, 2),
            };
            if k >= 1 && (k as usize) < caps.len() {
                let (a, b) = caps[k as usize];
                if a >= 0 {
                    out.extend_from_slice(&x[a as usize..b as usize]);
                }
                i += len;
            } else {
                out.push(c);
                i += 1;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
}

/// The backtracking matcher of `re_replace` (lookbehind and back references: no answer).
struct M<'a> {
    x: &'a [u16],
    multiline: bool,
    steps: u32,
    depth: u32,
    bad: bool,
}

type Caps = Vec<(i32, i32)>;

impl M<'_> {
    fn seq(&mut self, ns: &[Node], i: usize, caps: &mut Caps, k: &mut dyn FnMut(&mut Self, usize, &mut Caps) -> bool) -> bool {
        match ns.split_first() {
            None => k(self, i, caps),
            Some((n, rest)) => self.node(n, i, caps, &mut |m, j, c| m.seq(rest, j, c, k)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rep(&mut self, body: &Node, min: u32, max: Option<u32>, greedy: bool, count: u32, i: usize, caps: &mut Caps, k: &mut dyn FnMut(&mut Self, usize, &mut Caps) -> bool) -> bool {
        let more = max.is_none_or(|m| count < m);
        if count < min {
            return more && self.node(body, i, caps, &mut |m, j, c| m.rep(body, min, max, greedy, count + 1, j, c, k));
        }
        if greedy {
            (more && self.node(body, i, caps, &mut |m, j, c| j != i && m.rep(body, min, max, greedy, count + 1, j, c, k))) || k(self, i, caps)
        } else {
            k(self, i, caps) || (more && self.node(body, i, caps, &mut |m, j, c| j != i && m.rep(body, min, max, greedy, count + 1, j, c, k)))
        }
    }

    fn node(&mut self, n: &Node, i: usize, caps: &mut Caps, k: &mut dyn FnMut(&mut Self, usize, &mut Caps) -> bool) -> bool {
        // (the recursion is as deep as the match is long: bounded, like the steps)
        if self.steps == 0 || self.depth >= 3000 {
            self.bad = true;
            return false;
        }
        self.steps -= 1;
        self.depth += 1;
        let r = self.node1(n, i, caps, k);
        self.depth -= 1;
        r
    }

    fn node1(&mut self, n: &Node, i: usize, caps: &mut Caps, k: &mut dyn FnMut(&mut Self, usize, &mut Caps) -> bool) -> bool {
        let lt = |c: u16| matches!(c, 10 | 13 | 0x2028 | 0x2029);
        let word = |c: u16| c < 128 && ((c as u8).is_ascii_alphanumeric() || c == b'_' as u16);
        match n {
            Node::Empty => k(self, i, caps),
            Node::Set(set) => i < self.x.len() && set.has(self.x[i] as u32) && k(self, i + 1, caps),
            Node::Seq(ns) => self.seq(ns, i, caps, k),
            Node::Alt(ns) => ns.iter().any(|a| self.node(a, i, caps, k)),
            Node::Group(g, body) => {
                let g = *g as usize;
                self.node(body, i, caps, &mut |m, j, c| {
                    let old = c[g];
                    c[g] = (i as i32, j as i32);
                    if k(m, j, c) {
                        true
                    } else {
                        c[g] = old;
                        false
                    }
                })
            }
            Node::Rep { min, max, greedy, body, .. } => self.rep(body, *min, *max, *greedy, 0, i, caps, k),
            Node::Look { behind: false, neg, body, .. } => {
                let mut c2 = caps.clone();
                let ok = self.node(body, i, &mut c2, &mut |_, _, _| true);
                if *neg {
                    !ok && k(self, i, caps)
                } else if ok {
                    let old = std::mem::replace(caps, c2);
                    if k(self, i, caps) {
                        true
                    } else {
                        *caps = old;
                        false
                    }
                } else {
                    false
                }
            }
            Node::Look { .. } | Node::BackRef(_) | Node::NamedRef(_) => {
                self.bad = true;
                false
            }
            Node::Bol => (i == 0 || (self.multiline && lt(self.x[i - 1]))) && k(self, i, caps),
            Node::Eol => (i == self.x.len() || (self.multiline && lt(self.x[i]))) && k(self, i, caps),
            Node::WordB(want) => {
                let a = i > 0 && word(self.x[i - 1]);
                let b = i < self.x.len() && word(self.x[i]);
                ((a != b) == *want) && k(self, i, caps)
            }
        }
    }
}

/// The pattern's tree for matching `x` here. A `u` pattern: only for an ASCII subject and without `i` (there the unicode
/// mode matches as the other does), its `\p{…}` of a few properties replaced by the property's ASCII members.
fn re_parse(src: &str, fl: &str, x: &str) -> Option<rp::Regex> {
    let pf: String = fl.chars().filter(|c| "imsu".contains(*c)).collect();
    if fl.contains('v') {
        return None;
    }
    if !fl.contains('u') {
        return rp::parse(src, &pf);
    }
    if fl.contains('i') || !x.is_ascii() {
        return None;
    }
    let (mut out, mut in_class) = (String::new(), false);
    let mut cs = src.chars().peekable();
    while let Some(c) = cs.next() {
        match c {
            '\\' => match cs.next()? {
                'p' => {
                    let mut name = String::new();
                    if cs.next()? != '{' {
                        return None;
                    }
                    loop {
                        match cs.next()? {
                            '}' => break,
                            c => name.push(c),
                        }
                    }
                    let members = match name.as_str() {
                        "ID_Start" | "XID_Start" | "L" | "Letter" | "Alphabetic" | "Alpha" => "A-Za-z",
                        "ID_Continue" | "XID_Continue" => "A-Za-z0-9_",
                        "Lu" | "Uppercase_Letter" => "A-Z",
                        "Ll" | "Lowercase_Letter" => "a-z",
                        "Nd" | "N" | "Number" | "Decimal_Number" => "0-9",
                        _ => return None,
                    };
                    if in_class {
                        out.push_str(members);
                    } else {
                        out.push('[');
                        out.push_str(members);
                        out.push(']');
                    }
                }
                'P' => return None,
                e => {
                    out.push('\\');
                    out.push(e);
                }
            },
            '[' if !in_class => {
                in_class = true;
                out.push(c);
            }
            ']' if in_class => {
                in_class = false;
                out.push(c);
            }
            c => out.push(c),
        }
    }
    rp::parse(&out, &pf)
}

/// Whether /src/fl (not g, not y) matches somewhere in `x`; None: not answered.
fn re_test(src: &str, fl: &str, x: &str) -> Option<bool> {
    let re = re_parse(src, fl, x)?;
    let xu = units(x);
    if xu.len() > 8192 {
        return None;
    }
    let mut m = M { x: &xu, multiline: re.flags.multiline, steps: 400_000, depth: 0, bad: false };
    for start in 0..=xu.len() {
        let mut caps: Caps = vec![(-1, -1); re.ncap as usize];
        if m.node(&re.ast, start, &mut caps, &mut |_, _, _| true) {
            return Some(true);
        }
        if m.bad {
            return None;
        }
    }
    Some(false)
}

/// `x.replace(/src/fl, rep)` (all matches with g); None: not answered (a pattern outside regex_parse.rs or this matcher).
fn re_replace(src: &str, fl: &str, x: &str, rep: &str) -> Option<String> {
    if fl.contains('y') {
        return None;
    }
    let re = re_parse(src, fl, x)?;
    let (xu, ru) = (units(x), units(rep));
    if xu.len() > 8192 {
        return None;
    }
    let mut m = M { x: &xu, multiline: re.flags.multiline, steps: 400_000, depth: 0, bad: false };
    let mut out: Vec<u16> = Vec::new();
    let (mut at, mut from) = (0usize, 0usize);
    while from <= xu.len() {
        let mut caps: Caps = vec![(-1, -1); re.ncap as usize];
        let mut end = None;
        let mut start = from;
        while start <= xu.len() {
            if m.node(&re.ast, start, &mut caps, &mut |_, j, _| {
                end = Some(j);
                true
            }) {
                break;
            }
            if m.bad {
                return None;
            }
            start += 1;
        }
        let Some(end) = end else { break };
        caps[0] = (start as i32, end as i32);
        out.extend_from_slice(&xu[at..start]);
        subst(&mut out, &xu, &caps, &ru);
        at = end;
        if !fl.contains('g') || out.len() > 1 << 20 {
            break;
        }
        from = if end == start { end + 1 } else { end };
    }
    if at < xu.len() {
        out.extend_from_slice(&xu[at..]);
    }
    String::from_utf16(&out).ok()
}

/// The (pattern, flags) of the `new RegExp(…)` the module inits are predicted to run, in the order met. `inits`: the
/// module init functions in evaluation order.
pub fn predict(funcs: &[mir::Func], inits: &[DeclId]) -> Vec<(String, String)> {
    let mut ev = Ev { funcs: funcs.iter().map(|f| (f.id, f)).collect(), heap: Vec::new(), cells: Vec::new(), mods: FxHashMap::default(), steps: STEPS, last_new: STEPS, big: 0, depth: 0, out: Vec::new(), seen: FxHashSet::default(), joins: FxHashMap::default(), fprops: FxHashMap::default(), pins: Vec::new(), privs: 0, misses: None };
    if std::env::var("TSN_V2_DUMP").is_ok_and(|v| v == "rxpred") {
        ev.misses = Some(FxHashMap::default());
    }
    let t0 = std::time::Instant::now();
    for d in inits {
        if ev.steps == 0 {
            break;
        }
        ev.call(*d, V::Undef, &[], &[]);
    }
    if let Some(m) = &ev.misses {
        let mut v: Vec<(&String, &u32)> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        eprintln!("rxpred eval: {} ms, {} steps left, {} patterns; not modelled: {}", t0.elapsed().as_millis(), ev.steps, ev.out.len(), v.iter().take(40).map(|(k, n)| format!("{k} ×{n}")).collect::<Vec<_>>().join(", "));
    }
    ev.out
}
