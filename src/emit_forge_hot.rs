//! The glue's hot units: the functions the glue still defines (C functions Forge did not take: their fast loops, emit_c_fast.rs,
//! are C's alone) out of the glue, into units of their own, each with only the declarations its functions name. The glue is
//! then run-once code (-O0, its runtime headers precompiled) and tools/forge/forge-cc.sh compiles the units optimized in
//! parallel (and while Forge makes its object: src/compile.rs `forge_out`), cached by content. oxipng's: the glue with its
//! fast-loop functions at -O2 with LTO 21.8 s, -O0 7.1 s (and its loops 3.5x slower); apart: the glue 1.3 s, the units
//! about 3 s on 8 cores, the program as fast as `--release`.
//!
//! The glue's statements (one at a time, from its runtime #include on): a function's definition goes to a unit, a
//! prototype `extern` in its place; a `static` its functions name becomes a hidden global (the units declare it extern); a
//! unit takes the preprocessor lines but the #defines it does not name, the types, the externs of what it names.
use rustc_hash::{FxHashMap, FxHashSet};

const HIDDEN: &str = "__attribute__((visibility(\"hidden\"))) ";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// a preprocessor line (with its continuations)
    Pp,
    /// a function definition
    Def,
    /// a declaration (data, prototype, type)
    Decl,
    /// blank text
    Ws,
}

/// The file-scope statements of `s` from `start`: (kind, start, end)
fn statements(s: &str, start: usize) -> Vec<(Kind, usize, usize)> {
    let b = s.as_bytes();
    let n = b.len();
    let (mut i, mut depth, mut s0) = (start, 0i32, start);
    let mut res = Vec::new();
    let line_end = |i: usize| s[i..].find('\n').map_or(n, |k| i + k + 1);
    while i < n {
        let c = b[i];
        match c {
            b'"' | b'\'' => {
                i += 1;
                while i < n && b[i] != c {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = line_end(i) - 1;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = s[i + 2..].find("*/").map_or(n, |k| i + 2 + k + 1);
            }
            b'#' if depth == 0 && (i == 0 || b[i - 1] == b'\n') => {
                if s[s0..i].trim().is_empty() {
                    let mut j = i;
                    loop {
                        let e = line_end(j);
                        j = e;
                        if e < 2 || e >= n || b[e - 2] != b'\\' {
                            break;
                        }
                    }
                    res.push((Kind::Pp, s0, j));
                    s0 = j;
                    i = j;
                    continue;
                }
            }
            // the registrations (rt/tsn2_fnsrc.h, tsn2_fnsym.h): a line each, no `;`
            b'T' if depth == 0 && (i == 0 || b[i - 1] == b'\n') && ["TSN2_FNSYM(", "TSN2_FNSYMI(", "TSN2_FNSRC("].iter().any(|m| s[i..].starts_with(m)) => {
                if !s[s0..i].trim().is_empty() {
                    res.push((Kind::Decl, s0, i));
                } else if s0 < i {
                    res.push((Kind::Ws, s0, i));
                }
                let e = line_end(i);
                res.push((Kind::Decl, i, e));
                s0 = e;
                i = e;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    let mut k = i + 1;
                    while k < n && (b[k] == b' ' || b[k] == b'\t') {
                        k += 1;
                    }
                    if k >= n || b[k] == b'\n' || b[k] == b'/' {
                        let e = line_end(i);
                        res.push((Kind::Def, s0, e));
                        s0 = e;
                        i = e;
                        continue;
                    }
                }
            }
            b';' if depth == 0 => {
                let e = line_end(i);
                let rest = s[i + 1..e].trim();
                if rest.is_empty() || rest.starts_with("//") {
                    res.push((Kind::Decl, s0, e));
                    s0 = e;
                    i = e;
                    continue;
                }
                res.push((Kind::Decl, s0, i + 1));
                s0 = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if s0 < n {
        res.push((Kind::Ws, s0, n));
    }
    res
}

/// `t` without its comments (string and character literals kept)
fn uncomment(t: &str) -> String {
    let b = t.as_bytes();
    let mut o = String::with_capacity(t.len());
    let (mut i, mut from) = (0, 0);
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                o.push_str(&t[from..i]);
                i = t[i..].find('\n').map_or(b.len(), |k| i + k);
                from = i;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                o.push_str(&t[from..i]);
                o.push(' ');
                i = t[i + 2..].find("*/").map_or(b.len(), |k| i + 2 + k + 2);
                from = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    o.push_str(&t[from.min(t.len())..]);
    o
}

fn is_id(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The identifiers of `t`
fn idents(t: &str) -> impl Iterator<Item = &str> {
    t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| w.as_bytes().first().is_some_and(|c| !c.is_ascii_digit()))
}

/// `t` without its `__attribute__((…))`s
fn no_attrs(t: &str) -> String {
    let mut o = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(k) = rest.find("__attribute__") {
        o.push_str(&rest[..k]);
        let r = &rest[k + "__attribute__".len()..];
        let Some(open) = r.find('(') else {
            rest = r;
            break;
        };
        let mut d = 0;
        let mut end = r.len();
        for (j, c) in r[open..].char_indices() {
            match c {
                '(' => d += 1,
                ')' => {
                    d -= 1;
                    if d == 0 {
                        end = open + j + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        o.push(' ');
        rest = &r[end..];
    }
    o.push_str(rest);
    o
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Fn,
    Data,
    Type,
    /// glue-only (layout checks, registrations)
    Glue,
}

/// What a statement (comments out) declares: its name and kind
fn declares(t0: &str) -> (Option<String>, What) {
    let t0 = t0.trim();
    if ["_Static_assert", "TSN2_FNSRC(", "TSN2_FNSYM(", "TSN2_FNSYMI("].iter().any(|p| t0.starts_with(p)) {
        return (None, What::Glue);
    }
    let tagged = |kw: &str| {
        t0.strip_prefix(kw).is_some_and(|r| {
            let r = r.trim_start();
            let r = r.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').trim_start();
            r.starts_with('{') || r.starts_with(';')
        })
    };
    if t0.starts_with("typedef") || tagged("struct ") || tagged("union ") || tagged("enum ") || tagged("enum") {
        return (None, What::Type);
    }
    let mut h = t0;
    if let Some(k) = h.find('=') {
        h = &h[..k];
    }
    if let Some(k) = h.find('{') {
        h = &h[..k];
    }
    let h = no_attrs(h);
    let b = h.as_bytes();
    if !h.replace(' ', "").contains("(*")
        && let Some(p) = h.find('(')
    {
        let w = h[..p].trim_end();
        let st = w.bytes().rposition(|c| !is_id(c)).map_or(0, |k| k + 1);
        if st < w.len() && b[st].is_ascii_alphabetic() || st < w.len() && b[st] == b'_' {
            return (Some(w[st..].to_string()), What::Fn);
        }
    }
    const KW: &[&str] = &["static", "const", "extern", "volatile", "struct", "union", "enum", "unsigned", "signed", "int", "char", "void", "inline"];
    let name = idents(&h).filter(|w| !KW.contains(w) && !w.starts_with("TSN2_")).last();
    (name.map(str::to_string), What::Data)
}

/// The offset of a statement's first token (past blank and comments)
fn lead(t: &str) -> usize {
    let mut i = 0;
    loop {
        let r = &t[i..];
        let r2 = r.trim_start();
        i += r.len() - r2.len();
        if r2.starts_with("//") {
            i += r2.find('\n').map_or(r2.len(), |k| k + 1);
        } else if r2.starts_with("/*") {
            i += r2.find("*/").map_or(r2.len(), |k| k + 2);
        } else {
            return i;
        }
    }
}

/// Where a statement's `static` is (its first token, or past its leading `__attribute__((…))`s)
fn static_at(t: &str) -> Option<usize> {
    let mut k = lead(t);
    loop {
        let r = &t[k..];
        if r.starts_with("static ") {
            return Some(k);
        }
        let r = r.strip_prefix("__attribute__")?;
        let open = r.find('(')?;
        if !r[..open].trim().is_empty() {
            return None;
        }
        let mut d = 0;
        let mut end = None;
        for (j, c) in r[open..].char_indices() {
            match c {
                '(' => d += 1,
                ')' => {
                    d -= 1;
                    if d == 0 {
                        end = Some(open + j + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        k += "__attribute__".len() + end?;
        k += t[k..].len() - t[k..].trim_start().len();
    }
}

fn is_static(t: &str) -> bool {
    static_at(t).is_some()
}

/// A `static` statement as a hidden global (a definition: not `inline`, which would define no symbol)
fn hidden(t: &str, def: bool) -> String {
    let Some(k) = static_at(t) else {
        return t.to_string();
    };
    let rest = &t[k + "static ".len()..];
    let rest = if def { rest.strip_prefix("inline ").unwrap_or(rest) } else { rest };
    format!("{}{HIDDEN}{rest}", &t[..k])
}

/// The extern declaration of a statement's function or data (`t0`: its text without comments)
fn extern_decl(t0: &str, what: What) -> String {
    let t0 = t0.trim();
    let mut h: String = if what == What::Fn {
        let close = t0.find(')').unwrap_or(0);
        match t0.find('{') {
            Some(k) if k > close => t0[..k].to_string(),
            _ => t0.to_string(),
        }
    } else {
        // the declarator, without the initializer (the first `=` outside brackets) and attributes (sections)
        let (mut d, mut cut) = (0, t0.len());
        for (j, c) in t0.char_indices() {
            match c {
                '(' | '[' => d += 1,
                ')' | ']' => d -= 1,
                '=' if d == 0 => {
                    cut = j;
                    break;
                }
                _ => {}
            }
        }
        no_attrs(&t0[..cut]).replace("TSN2_ICSEC", "").replace("TSN2_PICSEC", "")
    };
    if let Some(k) = static_at(&h) {
        h.replace_range(k..k + "static ".len(), "");
    }
    let mut s = h.trim().trim_end_matches(';').trim_end();
    loop {
        let s2 = s.strip_prefix("static ").or_else(|| s.strip_prefix(HIDDEN)).or_else(|| s.strip_prefix("TSN2_UFN ")).or_else(|| s.strip_prefix("extern ")).or_else(|| s.strip_prefix("inline "));
        match s2 {
            Some(r) => s = r.trim_start(),
            None => break,
        }
    }
    h = format!("extern {HIDDEN}{s};\n");
    h
}

/// The functions `glue` keeps that are not run-once: not a module's static initializer (si_), not main
fn movable(t0: &str) -> bool {
    let h = t0[..t0.find('{').unwrap_or(t0.len())].trim_end();
    // (and the registrations run before main: constructors, destructors; and the functions marked cold, the generic bodies
    // of the receiver-contract functions: -O0 in the glue)
    !(h.contains(" si_") || h.contains(" main(") || h.starts_with("si_") || h.starts_with("main(") || h.contains("constructor") || h.contains("destructor") || h.contains("__attribute__((cold"))
}

/// Split the glue `c` (`glue`'s text): (the glue without its functions, the units). None: nothing to move.
pub fn split(c: &str, ncpu: usize) -> Option<(String, Vec<String>)> {
    const INC: &str = "#include \"tsn2_node.h\"\n";
    let at = c.rfind(INC)? + INC.len();
    let head = &c[..at];
    let stm = statements(c, at);
    struct Ent<'a> {
        kind: Kind,
        text: &'a str,
        t0: String,
        name: Option<String>,
        what: What,
    }
    let mut ents: Vec<Ent> = Vec::with_capacity(stm.len());
    for &(kind, a, b) in &stm {
        let text = &c[a..b];
        if matches!(kind, Kind::Pp | Kind::Ws) {
            ents.push(Ent { kind, text, t0: String::new(), name: None, what: What::Glue });
            continue;
        }
        let t0 = uncomment(text);
        let (name, what) = declares(&t0);
        let kind = if kind == Kind::Def && what == What::Fn { Kind::Def } else { Kind::Decl };
        ents.push(Ent { kind, text, t0, name, what });
    }
    let hot: Vec<usize> = (0..ents.len()).filter(|&i| ents[i].kind == Kind::Def && movable(&ents[i].t0)).collect();
    if hot.is_empty() {
        return None;
    }
    // what the units name: their functions' and types' identifiers, through the #defines they name
    let mut refs: FxHashSet<&str> = FxHashSet::default();
    for &i in &hot {
        refs.extend(idents(&ents[i].t0));
    }
    // (an identifier `<prefix><16 hex>[_<n>]`: the program's per-function data and types; a function's own data is named
    // through `##` too — its source positions `P_##fn` — so a unit declares all of its functions' data)
    let hexid = |w: &str| -> Option<String> {
        let w = match w.rfind('_') {
            Some(k) if k + 1 < w.len() && w[k + 1..].bytes().all(|c| c.is_ascii_digit()) && w.len() - k - 1 < 6 => &w[..k],
            _ => w,
        };
        (w.len() >= 16 && w[w.len() - 16..].bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))).then(|| w[w.len() - 16..].to_string())
    };
    let mut defs: FxHashMap<&str, &str> = FxHashMap::default();
    for e in &ents {
        if e.kind == Kind::Pp
            && let Some(r) = e.text.strip_prefix("#define ")
        {
            let name = &r[..r.bytes().position(|c| !is_id(c)).unwrap_or(r.len())];
            defs.insert(name, r);
        }
    }
    // a type of the program's (an identifier with an id: a struct's tag, an enum's constants) the units name, the others
    // (its id's types change with its function: a unit names only its own); through the #defines the units name
    let progtype = |e: &Ent| idents(&e.t0).any(|w| hexid(w).is_some());
    let mut types: FxHashSet<usize> = (0..ents.len()).filter(|&i| ents[i].what == What::Type && !progtype(&ents[i])).collect();
    let mut work: Vec<&str> = refs.iter().copied().collect();
    loop {
        while let Some(w) = work.pop() {
            if let Some(body) = defs.get(w) {
                for x in idents(body) {
                    if refs.insert(x) {
                        work.push(x);
                    }
                }
            }
        }
        for (i, e) in ents.iter().enumerate() {
            if e.what == What::Type && !types.contains(&i) && idents(&e.t0).any(|w| hexid(w).is_some() && refs.contains(w)) {
                types.insert(i);
                for x in idents(&e.t0) {
                    if refs.insert(x) {
                        work.push(x);
                    }
                }
            }
        }
        if work.is_empty() {
            break;
        }
    }
    let refhex: FxHashSet<String> = hot.iter().filter_map(|&i| ents[i].name.as_deref().and_then(|n| hexid(n))).collect();
    let named = |e: &Ent| -> bool { e.name.as_deref().is_some_and(|n| refs.contains(n) || (e.what == What::Data && hexid(n).is_some_and(|h| refhex.contains(&h)))) };
    // the units: by size, each to the smallest so far (about 256 KB of functions each, at most a unit per core)
    let total: usize = hot.iter().map(|&i| ents[i].text.len()).sum();
    let per = std::env::var("TSN_FORGE_HOTSIZE").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&v| v > 0).unwrap_or(256 << 10);
    let k = total.div_ceil(per).clamp(1, ncpu.max(1));
    let mut order = hot.clone();
    order.sort_by_key(|&i| (std::cmp::Reverse(ents[i].text.len()), ents[i].name.clone()));
    let mut sizes = vec![0usize; k];
    let mut unit_of: FxHashMap<usize, usize> = FxHashMap::default();
    for i in order {
        let j = (0..k).min_by_key(|&j| (sizes[j], j)).unwrap();
        sizes[j] += ents[i].text.len();
        unit_of.insert(i, j);
    }
    let moved: FxHashSet<&str> = hot.iter().filter_map(|&i| ents[i].name.as_deref()).collect();
    let mut glue = String::with_capacity(c.len());
    glue.push_str(head);
    let mut units: Vec<String> = (0..k).map(|_| String::from(head)).collect();
    for (i, e) in ents.iter().enumerate() {
        match (e.kind, e.what) {
            (Kind::Pp | Kind::Ws, _) => {
                glue.push_str(e.text);
                if let Some(r) = e.text.strip_prefix("#define ")
                    && !refs.contains(&r[..r.bytes().position(|c| !is_id(c)).unwrap_or(r.len())])
                {
                    continue;
                }
                for u in &mut units {
                    u.push_str(e.text);
                }
            }
            (Kind::Def, _) if unit_of.contains_key(&i) => {
                let x = extern_decl(&e.t0, What::Fn);
                let j = unit_of[&i];
                for (u, unit) in units.iter_mut().enumerate() {
                    if u == j {
                        unit.push_str(&hidden(e.text, true));
                    } else if named(e) {
                        unit.push_str(&x);
                    }
                }
                glue.push_str(&x);
            }
            (_, What::Glue) => glue.push_str(e.text),
            (_, What::Type) => {
                glue.push_str(e.text);
                if types.contains(&i) {
                    for u in &mut units {
                        u.push_str(e.text);
                    }
                }
            }
            _ => {
                let named = named(e) || e.name.as_deref().is_some_and(|n| moved.contains(n));
                if named && is_static(e.text) {
                    glue.push_str(&hidden(e.text, e.kind == Kind::Def));
                } else {
                    glue.push_str(e.text);
                }
                if named {
                    let x = if e.kind == Kind::Def || e.what == What::Data || is_static(e.text) { extern_decl(&e.t0, e.what) } else { format!("{}\n", e.text.trim()) };
                    for u in &mut units {
                        u.push_str(&x);
                    }
                }
            }
        }
    }
    Some((glue, units))
}
