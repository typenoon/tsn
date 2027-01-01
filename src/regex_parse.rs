//! Regular expression patterns → a tree (regex_c.rs emits C from it). ECMAScript syntax with Annex B in non-unicode mode.
//! Only what regex_c.rs compiles; `parse` returns None for everything else (the v flag, \p{..}, modifiers, duplicate group
//! names, the rarer Annex B escapes, anything malformed): the pattern then runs on the runtime's engine (libregexp).
//! When unsure: None.

/// A set of UTF-16 code units (code points with the u flag): sorted disjoint non-adjacent ranges.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Set(pub Vec<(u32, u32)>);

const LS: u32 = 0x17F; // long s: folds to s with /iu
const KV: u32 = 0x212A; // kelvin sign: folds to k with /iu

impl Set {
    pub fn range(a: u32, b: u32) -> Set {
        Set(vec![(a, b)])
    }
    fn of(v: &[(u32, u32)]) -> Set {
        let mut s = Set(v.to_vec());
        s.norm();
        s
    }
    fn norm(&mut self) {
        self.0.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(self.0.len());
        for &(a, b) in &self.0 {
            match out.last_mut() {
                Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        self.0 = out;
    }
    pub fn union(&mut self, o: &Set) {
        if o.0.is_empty() {
            return;
        }
        self.0.extend_from_slice(&o.0);
        self.norm();
    }
    pub fn has(&self, c: u32) -> bool {
        self.0.iter().any(|&(a, b)| a <= c && c <= b)
    }
    pub fn complement(&self, max: u32) -> Set {
        let (mut out, mut next) = (Vec::new(), 0u32);
        for &(a, b) in &self.0 {
            if a > next {
                out.push((next, a - 1));
            }
            next = b + 1;
        }
        if next <= max {
            out.push((next, max));
        }
        Set(out)
    }
    /// The members up to `max`.
    pub fn upto(&self, max: u32) -> Set {
        Set(self.0.iter().filter(|r| r.0 <= max).map(|&(a, b)| (a, b.min(max))).collect())
    }
    pub fn disjoint(&self, o: &Set) -> bool {
        let (mut i, mut j) = (0, 0);
        while i < self.0.len() && j < o.0.len() {
            let (a, b) = (self.0[i], o.0[j]);
            if a.1 < b.0 {
                i += 1;
            } else if b.1 < a.0 {
                j += 1;
            } else {
                return false;
            }
        }
        true
    }
    pub fn subset(&self, o: &Set) -> bool {
        self.0.iter().all(|&(a, b)| o.0.iter().any(|&(x, y)| x <= a && b <= y))
    }
    pub fn count(&self) -> u64 {
        self.0.iter().map(|&(a, b)| (b - a + 1) as u64).sum()
    }
    /// The only member.
    pub fn one(&self) -> Option<u32> {
        match self.0[..] {
            [(a, b)] if a == b => Some(a),
            _ => None,
        }
    }
}

pub fn word() -> Set {
    Set::of(&[(48, 57), (65, 90), (95, 95), (97, 122)])
}
pub fn line_term() -> Set {
    Set::of(&[(10, 10), (13, 13), (0x2028, 0x2029)])
}
fn digit() -> Set {
    Set::range(48, 57)
}
fn space() -> Set {
    Set::of(&[(9, 13), (32, 32), (0xA0, 0xA0), (0x1680, 0x1680), (0x2000, 0x200A), (0x2028, 0x2029), (0x202F, 0x202F), (0x205F, 0x205F), (0x3000, 0x3000), (0xFEFF, 0xFEFF)])
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Empty,
    /// one character of the set (case folding already applied)
    Set(Set),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(u32, Box<Node>),
    /// `caps`: the capture groups [a, b) inside
    Rep { min: u32, max: Option<u32>, greedy: bool, body: Box<Node>, caps: (u32, u32) },
    Look { behind: bool, neg: bool, body: Box<Node>, caps: (u32, u32) },
    BackRef(u32),
    NamedRef(String),
    Bol,
    Eol,
    /// \b (true) / \B
    WordB(bool),
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Flags {
    pub icase: bool,
    pub multiline: bool,
    pub dotall: bool,
    pub unicode: bool,
    pub sticky: bool,
}

pub struct Regex {
    pub ast: Node,
    pub flags: Flags,
    /// captures, group 0 included
    pub ncap: u32,
    /// (name, group)
    pub names: Vec<(String, u32)>,
}

/// Non-unicode Canonicalize (ES 22.2.2.7.3) of every code unit, and its inverse: the units in order of their canonical form.
struct Canon {
    canon: Vec<u16>,
    inv: rustc_hash::FxHashMap<u16, Vec<u16>>,
}
fn canon() -> &'static Canon {
    static T: std::sync::OnceLock<Canon> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut canon = Vec::with_capacity(65536);
        let mut inv: rustc_hash::FxHashMap<u16, Vec<u16>> = Default::default();
        for u in 0..65536u32 {
            let c = match char::from_u32(u) {
                Some(ch) => {
                    let mut up = ch.to_uppercase();
                    match (up.next(), up.next()) {
                        (Some(x), None) if !(u >= 128 && (x as u32) < 128) && (x as u32) <= 0xFFFF => x as u32,
                        _ => u,
                    }
                }
                None => u,
            };
            canon.push(c as u16);
            inv.entry(c as u16).or_default().push(u as u16);
        }
        Canon { canon, inv }
    })
}

/// The characters an i-flag matcher of set `a` accepts (CharacterSetMatcher: ch with Canonicalize(ch) = Canonicalize(x) for
/// an x of a).
fn fold(a: &Set, unicode: bool) -> Set {
    if unicode {
        // simple case folding, exact for Latin-1 subjects only (the classes with a Latin-1 member; regex_c.rs compiles u
        // patterns for one-byte subjects only)
        let mut out = a.clone();
        let mut class = |m: &[u32]| {
            if m.iter().any(|&c| a.has(c)) {
                out.0.extend(m.iter().map(|&c| (c, c)));
            }
        };
        for c in 'a' as u32..='z' as u32 {
            match c as u8 {
                b'k' => class(&[c, c - 32, KV]),
                b's' => class(&[c, c - 32, LS]),
                _ => class(&[c, c - 32]),
            }
        }
        for c in (0xE0..=0xFE).filter(|&c| c != 0xF7) {
            if c == 0xE5 { class(&[c, c - 32, 0x212B]) } else { class(&[c, c - 32]) }
        }
        class(&[0xFF, 0x178]);
        class(&[0xDF, 0x1E9E]);
        class(&[0xB5, 0x3BC, 0x39C]);
        out.norm();
        return out;
    }
    let t = canon();
    let n = a.count();
    let members = |s: &Set| -> Vec<u32> { s.0.iter().flat_map(|&(x, y)| x..=y.min(0xFFFF)).collect() };
    let points = |mut v: Vec<u32>| {
        v.sort_unstable();
        v.dedup();
        Set::of(&v.into_iter().map(|c| (c, c)).collect::<Vec<_>>())
    };
    if n <= 4096 {
        points(members(a).into_iter().flat_map(|u| t.inv[&t.canon[u as usize]].iter().map(|&x| x as u32)).collect())
    } else {
        let mut ca = vec![false; 65536];
        for u in members(a) {
            ca[t.canon[u as usize] as usize] = true;
        }
        points((0..65536u32).filter(|&u| ca[t.canon[u as usize] as usize]).collect())
    }
}

struct Parser {
    p: Vec<char>,
    i: usize,
    f: Flags,
    /// capture groups in the pattern (counted first: backreference or octal escape)
    ngroups: u32,
    named: bool,
    ncap: u32,
    names: Vec<(String, u32)>,
    /// set by a literal astral character in non-unicode mode (two code units; a quantifier binds the second)
    astral: bool,
    depth: u32,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.p.get(self.i).copied()
    }
    fn peek_at(&self, k: usize) -> Option<char> {
        self.p.get(self.i + k).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        let r = self.peek() == Some(c);
        self.i += r as usize;
        r
    }
    fn max(&self) -> u32 {
        if self.f.unicode { 0x10FFFF } else { 0xFFFF }
    }
    fn fold(&self, s: Set) -> Set {
        if self.f.icase { fold(&s, self.f.unicode) } else { s }
    }
    fn set(&self, s: Set) -> Node {
        Node::Set(self.fold(s))
    }
    fn disjunction(&mut self) -> Option<Node> {
        self.depth += 1;
        if self.depth > 100 {
            return None;
        }
        let mut alts = vec![self.alternative()?];
        while self.eat('|') {
            alts.push(self.alternative()?);
        }
        self.depth -= 1;
        Some(if alts.len() == 1 { alts.pop().unwrap() } else { Node::Alt(alts) })
    }
    fn alternative(&mut self) -> Option<Node> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let cap0 = self.ncap;
            self.astral = false;
            let (mut atom, quantifiable) = self.atom()?;
            if self.astral {
                if let Node::Seq(mut v) = atom {
                    atom = v.pop()?;
                    items.push(v.pop()?);
                }
            }
            match self.quantifier()? {
                None => items.push(atom),
                Some(_) if !quantifiable => return None,
                Some((min, max, greedy)) => items.push(Node::Rep { min, max, greedy, body: Box::new(atom), caps: (cap0 + 1, self.ncap + 1) }),
            }
        }
        Some(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap(),
            _ => Node::Seq(items),
        })
    }
    /// `{n}`, `{n,}`, `{n,m}` here; None (and not moved): something else
    fn braced(&mut self) -> Option<(u32, Option<u32>)> {
        let save = self.i;
        let r = self.braced_at();
        if r.is_none() {
            self.i = save;
        }
        r
    }
    fn braced_at(&mut self) -> Option<(u32, Option<u32>)> {
        let num = |s: &mut Self| -> Option<u32> {
            let (st, mut v) = (s.i, 0u64);
            while let Some(d) = s.peek().and_then(|c| c.to_digit(10)) {
                v = (v * 10 + d as u64).min(u32::MAX as u64);
                s.i += 1;
            }
            (s.i > st).then_some(v as u32)
        };
        if !self.eat('{') {
            return None;
        }
        let lo = num(self)?;
        let hi = if !self.eat(',') {
            Some(lo)
        } else if self.peek() == Some('}') {
            None
        } else {
            Some(num(self)?)
        };
        self.eat('}').then_some((lo, hi))
    }
    /// outer None: refused; inner None: no quantifier
    #[allow(clippy::type_complexity)]
    fn quantifier(&mut self) -> Option<Option<(u32, Option<u32>, bool)>> {
        let (min, max) = match self.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => match self.braced() {
                Some(b) => {
                    self.i -= 1; // (the closing brace, stepped over below)
                    b
                }
                None if self.f.unicode => return None,
                None => return Some(None),
            },
            _ => return Some(None),
        };
        self.i += 1;
        // counts this large are libregexp's business
        if max.is_some_and(|m| m < min) || min > 1 << 20 || max.is_some_and(|m| m > 1 << 20) {
            return None;
        }
        let greedy = !self.eat('?');
        Some(Some((min, max, greedy)))
    }
    /// a term without its quantifier; can it take one
    fn atom(&mut self) -> Option<(Node, bool)> {
        let c = self.peek()?;
        self.i += 1;
        let n = match c {
            '^' => return Some((Node::Bol, false)),
            '$' => return Some((Node::Eol, false)),
            '.' => {
                let s = if self.f.dotall { Set::range(0, self.max()) } else { line_term().complement(self.max()) };
                self.set(s)
            }
            '(' => {
                let r = self.group();
                self.astral = false;
                return r;
            }
            '[' => self.class()?,
            '\\' => return self.atom_escape(),
            '*' | '+' | '?' => return None,
            '{' => {
                // Annex B: a braced quantifier with nothing to repeat is an error; another '{' stands for itself
                self.i -= 1;
                if self.f.unicode || self.braced().is_some() {
                    return None;
                }
                self.i += 1;
                self.set(Set::range('{' as u32, '{' as u32))
            }
            '}' | ']' if self.f.unicode => return None,
            _ if !self.f.unicode && c as u32 > 0xFFFF => {
                let v = c as u32 - 0x10000;
                let unit = |u: u32| self.set(Set::range(u, u));
                let n = Node::Seq(vec![unit(0xD800 + (v >> 10)), unit(0xDC00 + (v & 0x3FF))]);
                self.astral = true;
                n
            }
            _ => self.set(Set::range(c as u32, c as u32)),
        };
        Some((n, true))
    }
    fn group(&mut self) -> Option<(Node, bool)> {
        if !self.eat('?') {
            self.ncap += 1;
            return self.capture();
        }
        let cap0 = self.ncap;
        let look = match (self.peek()?, self.peek_at(1)) {
            (':', _) => {
                self.i += 1;
                let d = self.disjunction()?;
                return self.eat(')').then_some((d, true));
            }
            ('=', _) => Some((1, false, false)),
            ('!', _) => Some((1, false, true)),
            ('<', Some('=')) => Some((2, true, false)),
            ('<', Some('!')) => Some((2, true, true)),
            ('<', _) => None,
            _ => return None, // modifiers
        };
        if let Some((n, behind, neg)) = look {
            self.i += n;
            let body = Box::new(self.disjunction()?);
            // (Annex B lets a lookahead take a quantifier: refused)
            return self.eat(')').then_some((Node::Look { behind, neg, body, caps: (cap0 + 1, self.ncap + 1) }, false));
        }
        self.i += 1;
        let st = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            self.i += 1;
        }
        let name: String = self.p[st..self.i].iter().collect();
        if !self.eat('>') || name.is_empty() || name.as_bytes()[0].is_ascii_digit() || self.names.iter().any(|n| n.0 == name) {
            return None;
        }
        self.ncap += 1;
        self.names.push((name, self.ncap));
        self.capture()
    }
    /// the rest of capture group `ncap`
    fn capture(&mut self) -> Option<(Node, bool)> {
        let k = self.ncap;
        let d = self.disjunction()?;
        self.eat(')').then(|| (Node::Group(k, Box::new(d)), true))
    }
    fn hex(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for k in 0..n {
            v = v * 16 + self.peek_at(k)?.to_digit(16)?;
        }
        self.i += n;
        Some(v)
    }
    /// after `\u`
    fn unicode_escape(&mut self) -> Option<u32> {
        if self.f.unicode && self.eat('{') {
            let (st, mut v) = (self.i, 0u32);
            while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                v = v.saturating_mul(16).saturating_add(d);
                self.i += 1;
            }
            return (self.i > st && self.eat('}') && v <= 0x10FFFF).then_some(v);
        }
        let v = self.hex(4)?;
        if self.f.unicode && (0xD800..0xDC00).contains(&v) && self.peek() == Some('\\') && self.peek_at(1) == Some('u') {
            let save = self.i;
            self.i += 2;
            match self.hex(4) {
                Some(lo) if (0xDC00..0xE000).contains(&lo) => return Some(0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00)),
                _ => self.i = save,
            }
        }
        Some(v)
    }
    fn class_escape(&self, c: char) -> Option<Set> {
        let word = || {
            let mut s = word();
            if self.f.unicode && self.f.icase {
                s.union(&Set::of(&[(LS, LS), (KV, KV)]));
            }
            s
        };
        Some(match c {
            'd' => digit(),
            'D' => digit().complement(self.max()),
            's' => space(),
            'S' => space().complement(self.max()),
            'w' => word(),
            'W' => word().complement(self.max()),
            _ => return None,
        })
    }
    /// a character escape; the backslash and the letter c are consumed
    fn char_escape(&mut self, c: char, in_class: bool) -> Option<u32> {
        Some(match c {
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            'f' => 12,
            'b' if in_class => 8,
            '0' if !self.peek().is_some_and(|d| d.is_ascii_digit()) => 0,
            'x' => match self.hex(2) {
                Some(v) => v,
                None if !self.f.unicode => 'x' as u32,
                None => return None,
            },
            'u' => match self.unicode_escape() {
                Some(v) => v,
                None if !self.f.unicode => 'u' as u32,
                None => return None,
            },
            'c' => {
                let l = self.peek().filter(|l| l.is_ascii_alphabetic())?;
                self.i += 1;
                l as u32 % 32
            }
            '-' if in_class => '-' as u32,
            _ if "^$\\.*+?()[]{}|/".contains(c) => c as u32,
            // Annex B: other characters stand for themselves (octal escapes, \k beside named groups: refused)
            _ if self.f.unicode || c.is_ascii_digit() || c == 'k' && self.named || c as u32 > 0xFFFF => return None,
            _ => c as u32,
        })
    }
    fn atom_escape(&mut self) -> Option<(Node, bool)> {
        let c = self.peek()?;
        self.i += 1;
        if let Some(s) = self.class_escape(c) {
            return Some((self.set(s), true));
        }
        match c {
            'b' => return Some((Node::WordB(true), false)),
            'B' => return Some((Node::WordB(false), false)),
            'p' | 'P' if self.f.unicode => return None,
            'k' if self.named || self.f.unicode => {
                if !self.eat('<') {
                    return None;
                }
                let st = self.i;
                while self.peek().is_some_and(|c| c != '>') {
                    self.i += 1;
                }
                let name = self.p[st..self.i].iter().collect();
                return self.eat('>').then_some((Node::NamedRef(name), true));
            }
            '1'..='9' => {
                let st = self.i - 1;
                while self.peek().is_some_and(|d| d.is_ascii_digit()) {
                    self.i += 1;
                }
                let v: u32 = self.p[st..self.i].iter().collect::<String>().parse().ok()?;
                // (else a legacy octal escape or the digit itself: refused)
                return (v <= self.ngroups).then_some((Node::BackRef(v), true));
            }
            _ => {}
        }
        let v = self.char_escape(c, false)?;
        Some((self.set(Set::range(v, v)), true))
    }
    /// Ok: a character; Err: the set of a class escape
    fn class_atom(&mut self) -> Option<Result<u32, Set>> {
        let c = self.peek()?;
        self.i += 1;
        if c != '\\' {
            // (an astral character in a non-unicode class is two units: refused)
            return (self.f.unicode || c as u32 <= 0xFFFF).then_some(Ok(c as u32));
        }
        let e = self.peek()?;
        self.i += 1;
        if let Some(s) = self.class_escape(e) {
            return Some(Err(s));
        }
        match e {
            'p' | 'P' if self.f.unicode => None,
            '1'..='9' => None,
            'c' if !self.f.unicode => {
                // Annex B: in a class a digit or _ makes a control character too
                let l = self.peek().filter(|l| l.is_ascii_alphanumeric() || *l == '_')?;
                self.i += 1;
                Some(Ok(l as u32 % 32))
            }
            _ => self.char_escape(e, true).map(Ok),
        }
    }
    fn class(&mut self) -> Option<Node> {
        let neg = self.eat('^');
        let mut set = Set::default();
        loop {
            if self.eat(']') {
                break;
            }
            let a = self.class_atom()?;
            if self.peek() == Some('-') && self.peek_at(1).is_some_and(|c| c != ']') {
                self.i += 1;
                match (a, self.class_atom()?) {
                    (Ok(x), Ok(y)) if x <= y => set.union(&Set::range(x, y)),
                    (Ok(_), Ok(_)) => return None,
                    _ if self.f.unicode => return None,
                    // Annex B: a class escape at either end: the three parts stand for themselves
                    (a, b) => {
                        for z in [a, b, Ok('-' as u32)] {
                            set.union(&z.map_or_else(|s| s, |x| Set::range(x, x)));
                        }
                    }
                }
            } else {
                set.union(&a.map_or_else(|s| s, |x| Set::range(x, x)));
            }
        }
        let s = self.fold(set);
        Some(Node::Set(if neg { s.complement(self.max()) } else { s }))
    }
}

/// Capture groups of a pattern, and whether some are named.
fn count_groups(p: &[char]) -> (u32, bool) {
    let (mut n, mut named, mut i, mut cls) = (0, false, 0, false);
    while i < p.len() {
        match p[i] {
            '\\' => i += 1,
            '[' => cls = true,
            ']' => cls = false,
            '(' if !cls => {
                let name = p.get(i + 1) == Some(&'?') && p.get(i + 2) == Some(&'<') && !matches!(p.get(i + 3), Some('=') | Some('!'));
                named |= name;
                n += (name || p.get(i + 1) != Some(&'?')) as u32;
            }
            _ => {}
        }
        i += 1;
    }
    (n, named)
}

fn resolve(n: &mut Node, names: &[(String, u32)]) -> bool {
    match n {
        Node::NamedRef(name) => match names.iter().find(|x| x.0 == *name) {
            Some(x) => {
                *n = Node::BackRef(x.1);
                true
            }
            None => false,
        },
        Node::Seq(v) | Node::Alt(v) => v.iter_mut().all(|x| resolve(x, names)),
        Node::Group(_, b) | Node::Rep { body: b, .. } | Node::Look { body: b, .. } => resolve(b, names),
        _ => true,
    }
}

pub fn parse(pattern: &str, flags: &str) -> Option<Regex> {
    let mut f = Flags::default();
    for c in flags.chars() {
        match c {
            'i' => f.icase = true,
            'm' => f.multiline = true,
            's' => f.dotall = true,
            'u' => f.unicode = true,
            'y' => f.sticky = true,
            'g' | 'd' => {}
            _ => return None,
        }
    }
    // A lone surrogate cannot be parsed as a Rust char. Use the runtime engine.
    let bytes = tsrs_core::stringutil::js_string_as_wtf8(pattern);
    let p: Vec<char> = std::str::from_utf8(&bytes).ok()?.chars().collect();
    let (ngroups, named) = count_groups(&p);
    if ngroups > 200 {
        return None;
    }
    let mut ps = Parser { p, i: 0, f, ngroups, named, ncap: 0, names: Vec::new(), astral: false, depth: 0 };
    let mut ast = ps.disjunction()?;
    if ps.i != ps.p.len() || ps.ncap != ngroups || !resolve(&mut ast, &ps.names) {
        return None;
    }
    Some(Regex { ast, flags: f, ncap: ngroups + 1, names: ps.names })
}
