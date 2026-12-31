//! WebAssembly, compiled ahead of time. tsn has no code generation at run time, so the modules a
//! program can instantiate are the ones found when it is compiled: every byte constant of its sources that is a valid wasm
//! module (a base64 or hex string, an array literal of bytes — recognized by content, whatever the variable or the library
//! is called), and the .wasm files $TSN_V2_WASM lists (`:` between them). Each becomes C (one C function per wasm function,
//! linear memory with bounds checks, traps as the specification says), registered at start under the hash of its bytes;
//! `new WebAssembly.Module(bytes)` (lib/node/internal/webassembly.ts, rt/tsn2_wasm.h) looks the hash up.
//! A module using SIMD is registered as such (CompileError at run time: programs that ship a SIMD build ship another one);
//! one using a proposal this translator does not have, with the reason.
//! Only programs that call a `__tsn2_wasm_` native (link set "wasm", lir_opt.rs) pay for any of this.
use super::{diag::json_str, nodelib};
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use tsrs_ast::SourceFile;
use tsrs_core::P;
use wasmparser::{BlockType, ConstExpr, DataKind, ElementItems, ElementKind, ExternalKind, FunctionBody, HeapType, Operator, Parser, Payload, RefType, TableInit, TypeRef, ValType, Validator, WasmFeatures};

type Res<T> = Result<T, String>;

/// A one-file program and its modules' C.
pub fn append(c: String, files: &[P<SourceFile>]) -> Res<String> {
    if !c.contains("\n#define TSN2_WASM 1\n") {
        return Ok(c);
    }
    let units: Vec<String> = collect_modules(files, 0, None)?.into_iter().map(|(_, t)| t.lines().filter(|l| !l.starts_with("#include")).collect::<Vec<_>>().join("\n")).collect();
    Ok(format!("{c}\n{}\n", units.join("\n")))
}

/// Keep relative paths relative to the invocation, including for cache lookups.
/// The executable depends on file contents even when the path list is unchanged.
pub(crate) fn external_modules() -> Vec<String> {
    std::env::var("TSN_V2_WASM").unwrap_or_default().split(':').filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

type Units = Vec<(String, String)>;

/// The C of every wasm module in a split build, plus one wasm.json entry per module.
pub fn modules(files: &[P<SourceFile>], entries: &mut Vec<String>) -> Res<Units> {
    let target = match std::env::var("TSN_V2_WASM_PART_BYTES") {
        Ok(v) if !v.is_empty() => v.parse::<usize>().map_err(|_| "TSN_V2_WASM_PART_BYTES must be a nonnegative byte count".to_owned())?,
        _ => DEFAULT_PART_BYTES,
    };
    collect_modules(files, target, Some(entries))
}

#[derive(Default)]
struct Input {
    bytes: Vec<u8>,
    h2: u64,
    sources: BTreeSet<(&'static str, String)>,
}

// The first hash names every symbol and file. Never silently overwrite a different module with the same name.
fn collect_modules(files: &[P<SourceFile>], target: usize, mut entries: Option<&mut Vec<String>>) -> Res<Units> {
    let mut inputs = BTreeMap::<u64, Input>::new();
    let mut add = |bytes: Vec<u8>, kind: &'static str, path: &str| -> Res<()> {
        let (h1, h2) = hash(&bytes);
        let input = match inputs.entry(h1) {
            std::collections::btree_map::Entry::Vacant(slot) => slot.insert(Input { bytes, h2, ..Input::default() }),
            std::collections::btree_map::Entry::Occupied(slot) => {
                if slot.get().bytes != bytes {
                    return Err(format!("different WebAssembly modules have the same generated name wasm{h1:016x}"));
                }
                slot.into_mut()
            }
        };
        if entries.is_some() {
            input.sources.insert((kind, path.to_owned()));
        }
        Ok(())
    };
    let mut found = Vec::new();
    for f in files.iter().filter(|f| !nodelib::is_lib_file(**f)) {
        constants(f.text(), &mut found);
        for b in found.drain(..) {
            add(b, "inline", f.file_name())?;
        }
    }
    for p in external_modules() {
        let b = std::fs::read(&p).map_err(|e| format!("cannot read {p} (TSN_V2_WASM): {e}"))?;
        if Validator::new().validate_all(&b).is_err() {
            return Err(format!("{p} (TSN_V2_WASM) is not a valid WebAssembly module"));
        }
        add(b, "file", &p)?;
    }
    let mut out = Vec::new();
    for (h1, input) in inputs {
        let h2 = input.h2;
        let (status, units) = emit_module(&input.bytes, (h1, h2), target);
        if let Some(report) = &mut entries {
            let sources = input.sources.iter().map(|(kind, path)| format!(r#"{{"kind":"{kind}","path":{}}}"#, json_str(path))).collect::<Vec<_>>().join(",");
            let names = units.iter().map(|(name, _)| json_str(name)).collect::<Vec<_>>().join(",");
            let (state, reason) = status.describe();
            let reason = reason.map_or_else(|| "null".to_owned(), json_str);
            report.push(format!(
                r#"{{"id":"wasm{h1:016x}","hash":"{h1:016x}{h2:016x}","bytes":{},"sources":[{sources}],"files":[{names}],"status":"{state}","reason":{reason}}}"#,
                input.bytes.len()
            ));
        }
        out.extend(units);
    }
    Ok(out)
}

/// The two hashes a module is registered under (tsn2_wasm.h computes the same).
fn hash(b: &[u8]) -> (u64, u64) {
    let (mut a, mut c) = (0xcbf29ce484222325u64, 0x9e3779b97f4a7c15u64);
    for &x in b {
        a = (a ^ x as u64).wrapping_mul(0x100000001b3);
        c = (c.rotate_left(5) ^ x as u64).wrapping_mul(0xff51afd7ed558ccd);
    }
    (a, c)
}

/// The byte constants of a source text that start like a wasm module (magic and version 1).
fn constants(t: &str, out: &mut Vec<Vec<u8>>) {
    let b = t.as_bytes();
    let b64 = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'-' | b'_');
    for (i, _) in t.match_indices("AGFzbQEAAA") {
        if i > 0 && b64(b[i - 1]) {
            continue;
        }
        let n = b[i..].iter().take_while(|c| b64(**c)).count();
        out.extend(base64(&b[i..i + n]));
    }
    let low = t.contains("0061736d01000000") || t.contains("0061736D01000000");
    if low {
        for (i, _) in t.match_indices("0061736").filter(|(i, _)| t[*i..].len() >= 16 && t[*i..*i + 16].eq_ignore_ascii_case("0061736d01000000")) {
            if i > 0 && b[i - 1].is_ascii_hexdigit() {
                continue;
            }
            let h: Vec<u8> = b[i..].iter().copied().take_while(u8::is_ascii_hexdigit).collect();
            out.extend(h.chunks(2).map(|c| std::str::from_utf8(c).ok().filter(|s| s.len() == 2).and_then(|s| u8::from_str_radix(s, 16).ok())).collect::<Option<Vec<u8>>>());
        }
    }
    for (i, _) in t.match_indices('[') {
        out.extend(byte_array(&b[i + 1..]));
    }
}
fn base64(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut n) = (0u32, 0);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            _ => 63,
        };
        acc = acc << 6 | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((acc >> n) as u8);
        }
    }
    Some(out)
}
/// The elements of an array literal (after its `[`) whose first eight are the wasm header, all of them byte literals.
fn byte_array(b: &[u8]) -> Option<Vec<u8>> {
    const HEAD: [u8; 8] = [0, 97, 115, 109, 1, 0, 0, 0];
    let mut out = Vec::new();
    let mut i = 0;
    let space = |i: &mut usize| {
        while *i < b.len() && b[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    loop {
        space(&mut i);
        if b.get(i) == Some(&b']') {
            return (out.len() >= 8).then_some(out);
        }
        let n = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
        let w = std::str::from_utf8(&b[i..i + n]).ok()?;
        let v = match w.strip_prefix("0x").or(w.strip_prefix("0X")) {
            Some(h) => u8::from_str_radix(h, 16).ok()?,
            None => w.parse::<u8>().ok()?,
        };
        if out.len() < 8 && v != HEAD[out.len()] {
            return None;
        }
        out.push(v);
        i += n;
        space(&mut i);
        match b.get(i) {
            Some(b',') => i += 1,
            Some(b']') => {}
            _ => return None,
        }
    }
}

/// What the translator has.
fn features() -> WasmFeatures {
    WasmFeatures::MUTABLE_GLOBAL | WasmFeatures::SATURATING_FLOAT_TO_INT | WasmFeatures::SIGN_EXTENSION | WasmFeatures::REFERENCE_TYPES | WasmFeatures::GC_TYPES | WasmFeatures::MULTI_VALUE | WasmFeatures::BULK_MEMORY | WasmFeatures::FLOATS | WasmFeatures::EXTENDED_CONST
}

enum Status {
    Ok,
    Simd,
    Unsupported(String),
    Invalid,
}

impl Status {
    fn describe(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Ok => ("ok", None),
            Self::Simd => ("simd", Some("a WebAssembly module using SIMD")),
            Self::Unsupported(reason) => ("unsupported", Some(reason)),
            Self::Invalid => ("invalid", Some("invalid WebAssembly module")),
        }
    }
}

#[cfg(test)]
fn module(b: &[u8], target: usize) -> Units {
    emit_module(b, hash(b), target).1
}

/// The C files of one constant (bytes that only start like a module are registered as not valid: the answer of validate()).
fn emit_module(b: &[u8], h: (u64, u64), target: usize) -> (Status, Units) {
    let valid = |f: WasmFeatures| Validator::new_with_features(f).validate_all(b).is_ok();
    let mut parts = Vec::new();
    let (state, code) = if valid(features()) {
        match translate(b, h.0, target) {
            Ok((c, units)) => {
                parts = units;
                (Status::Ok, c)
            }
            Err(e) => (Status::Unsupported(e), String::new()),
        }
    } else if valid(features() | WasmFeatures::SIMD | WasmFeatures::RELAXED_SIMD) {
        (Status::Simd, String::new())
    } else if Validator::new().validate_all(b).is_ok() {
        (Status::Unsupported("a WebAssembly module using a proposal past the 2.0 core".into()), String::new())
    } else {
        (Status::Invalid, String::new())
    };
    let status = match &state {
        Status::Ok => "0".into(),
        Status::Simd => "TSN2_WASM_SIMD".into(),
        Status::Unsupported(e) => c_str(e),
        Status::Invalid => "TSN2_WASM_INVALID".into(),
    };
    let w = format!("wasm{:016x}", h.0);
    let header = format!("// generated by tsn v2 (split: a WebAssembly module of {} bytes, src/wasm.rs)\n#include \"tsn2.h\"\n#include \"tsn2_node.h\"\n", b.len());
    let mut o = format!("{header}{code}");
    let body = if code.is_empty() { String::new() } else { format!(", {w}_body") };
    let _ = write!(o, "static TsnWDef {w}_def = {{ 0x{:016x}ull, 0x{:016x}ull, {}, {status}, NULL{body} }};\n__attribute__((constructor)) static void {w}_reg(void) {{ {w}_def.next = tsn2_wasm_defs; tsn2_wasm_defs = &{w}_def; }}\n", h.0, h.1, b.len());
    let mut files = vec![(format!("{w}.c"), o)];
    for (i, body) in parts.into_iter().enumerate() {
        files.push((format!("{w}_part{i}.c"), format!("{header}{body}")));
    }
    (state, files)
}

fn c_str(s: &str) -> String {
    let mut o = String::from("\"");
    for b in s.bytes() {
        match b {
            b'"' | b'\\' | b'?' => {
                o.push('\\');
                o.push(b as char);
            }
            32..=126 => o.push(b as char),
            _ => {
                let _ = write!(o, "\\{b:03o}");
            }
        }
    }
    o.push('"');
    o
}

/// A value type: i i32, j i64, f f32, d f64, r funcref (TsnWV's fields).
type Ty = char;
fn ty(t: ValType) -> Res<Ty> {
    Ok(match t {
        ValType::I32 => 'i',
        ValType::I64 => 'j',
        ValType::F32 => 'f',
        ValType::F64 => 'd',
        ValType::Ref(r) if r == RefType::FUNCREF => 'r',
        _ => return Err(format!("a WebAssembly module with values of type {t}")),
    })
}
fn ctype(t: Ty) -> &'static str {
    match t {
        'i' => "uint32_t",
        'j' => "uint64_t",
        'f' => "float",
        'd' => "double",
        _ => "TsnWRef *",
    }
}
#[derive(Clone)]
struct FTy {
    p: Vec<Ty>,
    r: Vec<Ty>,
}
impl FTy {
    fn sig(&self) -> String {
        format!("{}>{}", self.p.iter().collect::<String>(), self.r.iter().collect::<String>())
    }
    fn ret(&self) -> &'static str {
        self.r.first().map_or("void", |t| ctype(*t))
    }
    /// the C type of a function pointer
    fn ptr(&self) -> String {
        format!("{} (*)(TsnWI *{})", self.ret(), self.p.iter().map(|t| format!(", {}", ctype(*t))).collect::<String>())
    }
    fn proto(&self, name: &str) -> String {
        format!("{} {name}(TsnWI *I{})", self.ret(), self.p.iter().enumerate().map(|(k, t)| format!(", {} l{k}", ctype(*t))).collect::<String>())
    }
}

#[derive(Default)]
struct Mod<'a> {
    types: Vec<FTy>,
    /// type index of each function, the imported ones first
    funcs: Vec<u32>,
    nimp: usize,
    tables: usize,
    mems: usize,
    globals: Vec<Ty>,
    bodies: Vec<FunctionBody<'a>>,
    w: String,
}

fn e2s(e: wasmparser::Error) -> String {
    format!("a WebAssembly module ({e})")
}

// Units end on a whole function. The target excludes declarations and the module
// tables. Bound the number of translation units even for very small overrides.
const DEFAULT_PART_BYTES: usize = 1_000_000;
const MAX_PARTS: usize = 256;
const HIDDEN: &str = "__attribute__((visibility(\"hidden\")))";

// A separate part needs only the declarations used by call, memory.init and
// table.init. Indirect calls go through the instance, not a C symbol.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
enum Dependency {
    Call(u32),
    Data(u32),
    Elem(u32),
}

struct Segment {
    decl: String,
    size: String,
    values: String,
}

#[derive(Default)]
struct Part {
    text: String,
    deps: BTreeSet<Dependency>,
}

fn translate(b: &[u8], h: u64, target: usize) -> Res<(String, Vec<String>)> {
    let mut m = Mod { w: format!("wasm{h:016x}"), ..Default::default() };
    let w = m.w.clone();
    let (mut imps, mut exps, mut tabs, mut globs, mut init, mut mem, mut start) = (String::new(), String::new(), String::new(), String::new(), String::new(), "{ 0, 0 }".to_string(), -1i64);
    let (mut elements, mut data) = (Vec::new(), Vec::new());
    let (mut ni, mut ne, mut nt, mut ng, mut nelem, mut ndata) = (0, 0, 0, 0, 0, 0);
    let lim = |min: u64, max: Option<u64>| format!("{{ {min}u, {}u }}", max.unwrap_or(u32::MAX as u64).min(u32::MAX as u64));
    let name = |s: &str| if s.contains('\0') { Err("a WebAssembly module with a NUL character in a name".to_string()) } else { Ok(c_str(s)) };
    for p in Parser::new(0).parse_all(b) {
        match p.map_err(e2s)? {
            Payload::TypeSection(r) => {
                for t in r.into_iter_err_on_gc_types() {
                    let t = t.map_err(e2s)?;
                    m.types.push(FTy { p: t.params().iter().map(|x| ty(*x)).collect::<Res<_>>()?, r: t.results().iter().map(|x| ty(*x)).collect::<Res<_>>()? });
                    if m.types.last().is_some_and(|t| t.r.len() > 16) {
                        return Err("a WebAssembly function with more than 16 results".into());
                    }
                }
            }
            Payload::ImportSection(r) => {
                for i in r.into_imports() {
                    let i = i.map_err(e2s)?;
                    let (mn, n) = (name(i.module)?, name(i.name)?);
                    let d = match i.ty {
                        TypeRef::Func(t) => {
                            m.funcs.push(t);
                            m.nimp += 1;
                            format!("TSN2_W_FUNC, &{w}_t{t}, 0, 0, {{ 0, 0 }}")
                        }
                        TypeRef::Table(t) => {
                            ty(ValType::Ref(t.element_type))?;
                            m.tables += 1;
                            let _ = write!(tabs, "{}, ", lim(t.initial, t.maximum));
                            nt += 1;
                            format!("TSN2_W_TABLE, NULL, 0, 0, {}", lim(t.initial, t.maximum))
                        }
                        TypeRef::Memory(t) => {
                            m.mems += 1;
                            mem = lim(t.initial, t.maximum);
                            format!("TSN2_W_MEM, NULL, 0, 0, {mem}")
                        }
                        TypeRef::Global(t) => {
                            let g = ty(t.content_type)?;
                            m.globals.push(g);
                            let _ = write!(globs, "{{ '{g}', {} }}, ", t.mutable as u8);
                            ng += 1;
                            format!("TSN2_W_GLOBAL, NULL, '{g}', {}, {{ 0, 0 }}", t.mutable as u8)
                        }
                        _ => return Err("a WebAssembly module importing a tag".into()),
                    };
                    let _ = writeln!(imps, "  {{ {mn}, {n}, {d} }},");
                    ni += 1;
                }
            }
            Payload::FunctionSection(r) => {
                for t in r {
                    m.funcs.push(t.map_err(e2s)?);
                }
            }
            Payload::TableSection(r) => {
                for t in r {
                    let t = t.map_err(e2s)?;
                    ty(ValType::Ref(t.ty.element_type))?;
                    if !matches!(t.init, TableInit::RefNull) {
                        return Err("a WebAssembly table with an initial value".into());
                    }
                    m.tables += 1;
                    nt += 1;
                    let _ = write!(tabs, "{}, ", lim(t.ty.initial, t.ty.maximum));
                }
            }
            Payload::MemorySection(r) => {
                for t in r {
                    let t = t.map_err(e2s)?;
                    m.mems += 1;
                    mem = lim(t.initial, t.maximum);
                }
            }
            Payload::GlobalSection(r) => {
                for g in r {
                    let g = g.map_err(e2s)?;
                    let t = ty(g.ty.content_type)?;
                    let x = const_expr(&m, g.init_expr)?;
                    let _ = writeln!(init, "  I->g[{}]->v.{t} = {x};", m.globals.len());
                    m.globals.push(t);
                    ng += 1;
                    let _ = write!(globs, "{{ '{t}', {} }}, ", g.ty.mutable as u8);
                }
            }
            Payload::ExportSection(r) => {
                for x in r {
                    let x = x.map_err(e2s)?;
                    let k = match x.kind {
                        ExternalKind::Func => "TSN2_W_FUNC",
                        ExternalKind::Table => "TSN2_W_TABLE",
                        ExternalKind::Memory => "TSN2_W_MEM",
                        ExternalKind::Global => "TSN2_W_GLOBAL",
                        _ => return Err("a WebAssembly module exporting a tag".into()),
                    };
                    let _ = writeln!(exps, "  {{ {}, {k}, {} }},", name(x.name)?, x.index);
                    ne += 1;
                }
            }
            Payload::StartSection { func, .. } => start = func as i64,
            Payload::ElementSection(r) => {
                for e in r {
                    let e = e.map_err(e2s)?;
                    let mut items = Vec::new();
                    match e.items {
                        ElementItems::Functions(f) => {
                            for x in f {
                                items.push(x.map_err(e2s)?.to_string());
                            }
                        }
                        ElementItems::Expressions(t, xs) => {
                            ty(ValType::Ref(t))?;
                            for x in xs {
                                let mut ops = x.map_err(e2s)?.get_operators_reader();
                                items.push(match ops.read().map_err(e2s)? {
                                    Operator::RefNull { .. } => "0xffffffffu".into(),
                                    Operator::RefFunc { function_index } => function_index.to_string(),
                                    _ => return Err("a WebAssembly element segment with computed items".into()),
                                });
                            }
                        }
                    }
                    let n = items.len();
                    elements.push(Segment {
                        decl: format!("const uint32_t {w}_e{nelem}[]"),
                        size: format!("#define {w}_en{nelem} {n}"),
                        values: format!(" {} ", if n == 0 { "0".into() } else { items.join(", ") }),
                    });
                    match e.kind {
                        ElementKind::Active { table_index, offset_expr } => {
                            let x = const_expr(&m, offset_expr)?;
                            let _ = writeln!(init, "  tsn2_w_elems(I, {}, {nelem}, {w}_e{nelem}, {n}, {x});", table_index.unwrap_or(0));
                        }
                        ElementKind::Declared => {
                            let _ = writeln!(init, "  I->edrop[{nelem}] = 1;");
                        }
                        ElementKind::Passive => {}
                    }
                    nelem += 1;
                }
            }
            Payload::DataSection(r) => {
                for d in r {
                    let d = d.map_err(e2s)?;
                    let n = d.data.len();
                    let mut values = String::new();
                    for x in d.data {
                        let _ = write!(values, "{x},");
                    }
                    data.push(Segment {
                        decl: format!("const uint8_t {w}_d{ndata}[]"),
                        size: format!("#define {w}_dn{ndata} {n}"),
                        values: if n == 0 { "0".into() } else { values },
                    });
                    if let DataKind::Active { offset_expr, .. } = d.kind {
                        let x = const_expr(&m, offset_expr)?;
                        let _ = writeln!(init, "  tsn2_w_data(I, {ndata}, {w}_d{ndata}, {n}, {x});");
                    }
                    ndata += 1;
                }
            }
            Payload::CodeSectionEntry(body) => m.bodies.push(body),
            _ => {}
        }
    }
    let mut o = String::new();
    for (k, t) in m.types.iter().enumerate() {
        let args: String = t.p.iter().enumerate().map(|(k, c)| format!(", a[{k}].{c}")).collect();
        let call = format!("(({})code)(I{args})", t.ptr());
        let set = t.r.first().map(|c| format!("r[0].{c} = ")).unwrap_or_default();
        let rest: String = (1..t.r.len()).map(|k| format!(" r[{k}] = tsn2_w_mv[{k}];")).collect();
        let _ = writeln!(o, "static void {w}_x{k}(void *code, TsnWI *I, const TsnWV *a, TsnWV *r) {{ (void)a; (void)r; {set}{call};{rest} }}");
        let (p, r): (String, String) = (t.p.iter().collect(), t.r.iter().collect());
        let _ = writeln!(o, "static const TsnWFT {w}_t{k} = {{ \"{p}\", \"{r}\", 0x{:016x}ull, {w}_x{k} }};", hash(t.sig().as_bytes()).0);
    }
    let bodies = std::mem::take(&mut m.bodies);
    let mut parts = Vec::new();
    let mut tail = Part::default();
    let split_candidate = target != 0 && bodies.len() > 1;
    // Keep at most the first batch undecided. If it is the entire module, all
    // names remain static and the generated C is identical to single-unit mode.
    let mut first = Vec::new();
    if split_candidate {
        let mut bytes = 0;
        for (k, body) in bodies.iter().enumerate() {
            if bytes >= target && parts.len() + 1 < MAX_PARTS {
                for text in first.drain(..) {
                    let _ = write!(tail.text, "{HIDDEN} {text}");
                }
                parts.push(std::mem::take(&mut tail));
                bytes = 0;
            }
            if parts.is_empty() {
                let mut text = String::new();
                func(&mut text, &m, m.nimp + k, body, Some(&mut tail.deps))?;
                bytes += text.len() + "static ".len();
                first.push(text);
            } else {
                let start = tail.text.len();
                let _ = write!(tail.text, "{HIDDEN} ");
                func(&mut tail.text, &m, m.nimp + k, body, Some(&mut tail.deps))?;
                bytes += tail.text.len() - start;
            }
        }
    }
    let split = !parts.is_empty();
    let scope = if split { HIDDEN } else { "static" };
    let proto = |k: usize| m.types[m.funcs[k] as usize].proto(&format!("{w}_f{k}"));
    for k in 0..m.funcs.len() {
        let _ = writeln!(o, "{scope} {};", proto(k));
    }
    for seg in elements.iter().chain(&data) {
        let _ = writeln!(o, "{scope} {} = {{{}}};\n{}", seg.decl, seg.values, seg.size);
    }
    for k in 0..m.nimp {
        let ti = m.funcs[k];
        let t = &m.types[ti as usize];
        let n = t.p.len();
        let sets: String = t.p.iter().enumerate().map(|(k, c)| format!(" a[{k}].{c} = l{k};")).collect();
        let rest: String = (1..t.r.len()).map(|k| format!(" tsn2_w_mv[{k}] = r[{k}];")).collect();
        let ret = t.r.first().map(|c| format!(" return r[0].{c};")).unwrap_or_default();
        let _ = writeln!(o, "{scope} {} {{ TsnWV a[{}], r[{}];{sets} tsn2_w_import(I, {k}, &{w}_t{ti}, a, r);{rest}{ret} }}", proto(k), n.max(1), t.r.len().max(1));
    }
    // The last batch shares the module owner. Keep its tables, imports, constant
    // segments and constructor in one object, irrespective of how many parts.
    if split {
        o.push_str(&tail.text);
    } else if split_candidate {
        for text in first {
            let _ = write!(o, "static {text}");
        }
    } else {
        for (k, body) in bodies.iter().enumerate() {
            o.push_str("static ");
            func(&mut o, &m, m.nimp + k, body, None)?;
        }
    }
    let mut units = Vec::with_capacity(parts.len());
    for part in parts {
        let mut unit = String::new();
        for dep in part.deps {
            let seg = match dep {
                Dependency::Call(k) => {
                    let _ = writeln!(unit, "{scope} {};", proto(k as usize));
                    continue;
                }
                Dependency::Data(k) => &data[k as usize],
                Dependency::Elem(k) => &elements[k as usize],
            };
            let _ = writeln!(unit, "extern {scope} {};\n{}", seg.decl, seg.size);
        }
        unit.push_str(&part.text);
        units.push(unit);
    }
    let _ = writeln!(o, "static void {w}_init(TsnWI *I) {{\n{init}}}");
    let list = |o: &mut String, ty: &str, n: &str, body: &str| {
        let _ = writeln!(o, "static const {ty} {w}_{n}[] = {{\n{}}};", if body.is_empty() { "  { 0 }\n" } else { body });
    };
    let fns: String = m.funcs.iter().enumerate().map(|(k, t)| format!("  {{ (void *){w}_f{k}, &{w}_t{t} }},\n")).collect();
    list(&mut o, "TsnWFn", "fns", &fns);
    list(&mut o, "TsnWImp", "imps", &imps);
    list(&mut o, "TsnWExp", "exps", &exps);
    list(&mut o, "TsnWLim", "tabs", &tabs);
    list(&mut o, "TsnWGT", "globs", &globs);
    let nf = m.funcs.len();
    let nm = m.mems;
    let _ = writeln!(o, "#define {w}_body {nf}, {}, {ni}, {ne}, {nt}, {ng}, {nm}, {nelem}, {ndata}, {start}, {mem}, {w}_fns, {w}_imps, {w}_exps, {w}_tabs, {w}_globs, {w}_init", m.nimp);
    Ok((o, units))
}

fn float32(bits: u32) -> String {
    format!("tsn2_w_f32(0x{bits:08x}u)")
}
fn float64(bits: u64) -> String {
    format!("tsn2_w_f64(0x{bits:016x}ull)")
}

/// A constant expression (a global's initial value, a segment's offset) as C.
fn const_expr(m: &Mod, x: ConstExpr) -> Res<String> {
    let mut st: Vec<String> = Vec::new();
    for op in x.get_operators_reader() {
        let v = match op.map_err(e2s)? {
            Operator::I32Const { value } => format!("{}u", value as u32),
            Operator::I64Const { value } => format!("{}ull", value as u64),
            Operator::F32Const { value } => float32(value.bits()),
            Operator::F64Const { value } => float64(value.bits()),
            Operator::GlobalGet { global_index } => format!("I->g[{global_index}]->v.{}", m.globals[global_index as usize]),
            Operator::RefNull { .. } => "NULL".into(),
            Operator::RefFunc { function_index } => format!("&I->fr[{function_index}]"),
            Operator::End => continue,
            op @ (Operator::I32Add | Operator::I64Add | Operator::I32Sub | Operator::I64Sub | Operator::I32Mul | Operator::I64Mul) => {
                let (b, a) = (st.pop().unwrap_or_default(), st.pop().unwrap_or_default());
                let c = match op {
                    Operator::I32Add | Operator::I64Add => '+',
                    Operator::I32Sub | Operator::I64Sub => '-',
                    _ => '*',
                };
                format!("({a} {c} {b})")
            }
            op => return Err(format!("a WebAssembly constant expression with {}", op_name(&op))),
        };
        st.push(v);
    }
    st.pop().ok_or_else(|| "a WebAssembly constant expression without a value".into())
}

fn op_name(op: &Operator) -> String {
    let s = format!("{op:?}");
    s.split([' ', '{', '(']).next().unwrap_or("").to_string()
}

#[derive(PartialEq, Clone, Copy)]
enum FK {
    Block,
    Loop,
    If,
    Else,
    Func,
}
struct Frame {
    k: FK,
    label: usize,
    p: Vec<Ty>,
    r: Vec<Ty>,
    /// operand stack height below the parameters
    height: usize,
    /// a branch goes to its end label
    used: bool,
}

/// One function: the operand stack is C variables named by depth and type (`s3i`), so the value a block leaves is already
/// where the code after it expects it; branches are gotos.
struct F<'m, 'd> {
    m: &'m Mod<'m>,
    o: String,
    st: Vec<Ty>,
    fr: Vec<Frame>,
    vars: BTreeSet<(usize, Ty)>,
    locals: Vec<Ty>,
    labels: usize,
    /// Some(n): unreachable code, n blocks deep in it
    dead: Option<usize>,
    mem: bool,
    deps: Option<&'d mut BTreeSet<Dependency>>,
}

fn func(o: &mut String, m: &Mod, idx: usize, body: &FunctionBody, deps: Option<&mut BTreeSet<Dependency>>) -> Res<()> {
    let t = &m.types[m.funcs[idx] as usize];
    let mut locals = t.p.clone();
    for l in body.get_locals_reader().map_err(e2s)? {
        let (n, x) = l.map_err(e2s)?;
        let x = ty(x)?;
        locals.extend(std::iter::repeat_n(x, n as usize));
    }
    let top = Frame { k: FK::Func, label: 0, p: vec![], r: t.r.clone(), height: 0, used: false };
    let mut f = F { m, o: String::new(), st: vec![], fr: vec![top], vars: BTreeSet::new(), locals, labels: 0, dead: None, mem: false, deps };
    for op in body.get_operators_reader().map_err(e2s)? {
        f.op(op.map_err(e2s)?)?;
    }
    let _ = writeln!(o, "{} {{", t.proto(&format!("{}_f{idx}", m.w)));
    let mut by: FxHashMap<Ty, Vec<String>> = FxHashMap::default();
    for (d, t) in &f.vars {
        by.entry(*t).or_default().push(format!("s{d}{t} = 0"));
    }
    for (k, t) in f.locals.iter().enumerate().skip(t.p.len()) {
        by.entry(*t).or_default().push(format!("l{k} = 0"));
    }
    for t in ['i', 'j', 'f', 'd', 'r'] {
        if let Some(v) = by.get(&t) {
            let _ = writeln!(o, "  {}{};", if t == 'r' { "TsnWRef " } else { ctype(t) }, v.iter().map(|x| if t == 'r' { format!("*{x}") } else { format!(" {x}") }).collect::<Vec<_>>().join(","));
        }
    }
    if f.mem {
        o.push_str("  TsnWMem *const M = I->m;\n");
    }
    o.push_str(&f.o);
    o.push_str("}\n");
    Ok(())
}

impl F<'_, '_> {
    fn var(&mut self, d: usize, t: Ty) -> String {
        self.vars.insert((d, t));
        format!("s{d}{t}")
    }
    fn push(&mut self, t: Ty) -> String {
        self.st.push(t);
        self.var(self.st.len() - 1, t)
    }
    fn pop(&mut self) -> Res<(String, Ty)> {
        let t = self.st.pop().ok_or("a WebAssembly function (internal error: empty operand stack)")?;
        let d = self.st.len();
        Ok((self.var(d, t), t))
    }
    fn popn(&mut self, n: usize) -> Res<Vec<(String, Ty)>> {
        let mut v = (0..n).map(|_| self.pop()).collect::<Res<Vec<_>>>()?;
        v.reverse();
        Ok(v)
    }
    fn line(&mut self, s: std::fmt::Arguments) {
        let _ = writeln!(self.o, "  {s}");
    }
    fn block_type(&self, b: BlockType) -> Res<(Vec<Ty>, Vec<Ty>)> {
        Ok(match b {
            BlockType::Empty => (vec![], vec![]),
            BlockType::Type(t) => (vec![], vec![ty(t)?]),
            BlockType::FuncType(i) => (self.m.types[i as usize].p.clone(), self.m.types[i as usize].r.clone()),
        })
    }
    fn enter(&mut self, k: FK, b: BlockType) -> Res<()> {
        let (p, r) = self.block_type(b)?;
        self.labels += 1;
        let height = self.st.len() - p.len();
        self.fr.push(Frame { k, label: self.labels, p, r, height, used: false });
        Ok(())
    }
    /// the C statements of a branch `d` frames out (the operands stay on the stack)
    fn branch(&mut self, d: u32) -> String {
        let k = self.fr.len() - 1 - d as usize;
        let (label, height, types, is_func) = {
            let t = &mut self.fr[k];
            t.used = true;
            (t.label, t.height, if t.k == FK::Loop { t.p.clone() } else { t.r.clone() }, t.k == FK::Func)
        };
        let src = self.st.len() - types.len();
        if is_func {
            return self.ret(src, &types);
        }
        let mut s = String::new();
        if src != height {
            for (j, t) in types.iter().enumerate() {
                let (a, b) = (self.var(height + j, *t), self.var(src + j, *t));
                let _ = write!(s, "{a} = {b}; ");
            }
        }
        s + &format!("goto L{label};")
    }
    fn ret(&mut self, src: usize, types: &[Ty]) -> String {
        let mut s = String::new();
        for (j, t) in types.iter().enumerate().skip(1) {
            let v = self.var(src + j, *t);
            let _ = write!(s, "tsn2_w_mv[{j}].{t} = {v}; ");
        }
        match types.first() {
            Some(t) => {
                let v = self.var(src, *t);
                s + &format!("return {v};")
            }
            None => s + "return;",
        }
    }
    /// `code` is a C call of type `t` with everything but the arguments in it: pops them, pushes the results.
    fn call(&mut self, t: &FTy, head: &str) -> Res<()> {
        let a: String = self.popn(t.p.len())?.into_iter().map(|(v, _)| format!(", {v}")).collect();
        let vs: Vec<String> = t.r.iter().map(|c| self.push(*c)).collect();
        match vs.first() {
            Some(v) => self.line(format_args!("{v} = {head}{a});")),
            None => self.line(format_args!("{head}{a});")),
        }
        for (k, v) in vs.iter().enumerate().skip(1) {
            self.line(format_args!("{v} = tsn2_w_mv[{k}].{};", t.r[k]));
        }
        Ok(())
    }
    fn end(&mut self) -> Res<()> {
        let live = self.dead.take().is_none();
        let f = self.fr.pop().ok_or("a WebAssembly function (internal error: no open block)")?;
        match f.k {
            FK::Func => {
                if live {
                    let src = self.st.len() - f.r.len();
                    let s = self.ret(src, &f.r);
                    self.line(format_args!("{s}"));
                }
                return Ok(());
            }
            FK::If | FK::Else => self.line(format_args!("}}")),
            _ => {}
        }
        if f.k != FK::Loop && f.used {
            self.line(format_args!("L{}:;", f.label));
        }
        self.st.truncate(f.height);
        for t in &f.r {
            self.push(*t);
        }
        Ok(())
    }
    fn op(&mut self, op: Operator) -> Res<()> {
        use Operator as O;
        if let Some(n) = self.dead {
            match op {
                O::Block { .. } | O::Loop { .. } | O::If { .. } => self.dead = Some(n + 1),
                O::End if n > 0 => self.dead = Some(n - 1),
                O::End => self.end()?,
                O::Else if n == 0 => self.else_()?,
                _ => {}
            }
            return Ok(());
        }
        match op {
            O::Nop => {}
            O::Unreachable => {
                self.line(format_args!("tsn2_w_trap(TSN2_WT_UNREACHABLE);"));
                self.dead = Some(0);
            }
            O::Block { blockty } => self.enter(FK::Block, blockty)?,
            O::Loop { blockty } => {
                self.enter(FK::Loop, blockty)?;
                let l = self.labels;
                self.line(format_args!("L{l}:;"));
            }
            O::If { blockty } => {
                let (c, _) = self.pop()?;
                self.enter(FK::If, blockty)?;
                self.line(format_args!("if ({c}) {{"));
            }
            O::Else => self.else_()?,
            O::End => self.end()?,
            O::Br { relative_depth } => {
                let s = self.branch(relative_depth);
                self.line(format_args!("{s}"));
                self.dead = Some(0);
            }
            O::BrIf { relative_depth } => {
                let (c, _) = self.pop()?;
                let s = self.branch(relative_depth);
                self.line(format_args!("if ({c}) {{ {s} }}"));
            }
            O::BrTable { targets } => {
                let (c, _) = self.pop()?;
                self.line(format_args!("switch ({c}) {{"));
                for (k, t) in targets.targets().enumerate() {
                    let t = t.map_err(e2s)?;
                    let s = self.branch(t);
                    self.line(format_args!("case {k}: {s}"));
                }
                let s = self.branch(targets.default());
                self.line(format_args!("default: {s} }}"));
                self.dead = Some(0);
            }
            O::Return => {
                let r = self.fr[0].r.clone();
                let src = self.st.len() - r.len();
                let s = self.ret(src, &r);
                self.line(format_args!("{s}"));
                self.dead = Some(0);
            }
            O::Call { function_index } => {
                if let Some(deps) = &mut self.deps { deps.insert(Dependency::Call(function_index)); }
                let t = self.m.types[self.m.funcs[function_index as usize] as usize].clone();
                let head = format!("{}_f{function_index}(I", self.m.w);
                self.call(&t, &head)?;
            }
            O::CallIndirect { type_index, table_index } => {
                let t = self.m.types[type_index as usize].clone();
                let (i, _) = self.pop()?;
                self.line(format_args!("{{ TsnWRef *R = tsn2_w_ref(I->t[{table_index}], {i}, 0x{:016x}ull);", hash(t.sig().as_bytes()).0));
                let head = format!("(({})R->code)(R->inst", t.ptr());
                self.call(&t, &head)?;
                self.line(format_args!("}}"));
            }
            O::Drop => {
                self.pop()?;
            }
            O::Select | O::TypedSelect { .. } => {
                let v = self.popn(3)?;
                let r = self.push(v[0].1);
                self.line(format_args!("{r} = {} ? {} : {};", v[2].0, v[0].0, v[1].0));
            }
            O::LocalGet { local_index } => {
                let r = self.push(self.locals[local_index as usize]);
                self.line(format_args!("{r} = l{local_index};"));
            }
            O::LocalSet { local_index } => {
                let (v, _) = self.pop()?;
                self.line(format_args!("l{local_index} = {v};"));
            }
            O::LocalTee { local_index } => {
                let (v, t) = self.pop()?;
                self.push(t);
                self.line(format_args!("l{local_index} = {v};"));
            }
            O::GlobalGet { global_index } => {
                let t = self.m.globals[global_index as usize];
                let r = self.push(t);
                self.line(format_args!("{r} = I->g[{global_index}]->v.{t};"));
            }
            O::GlobalSet { global_index } => {
                let (v, t) = self.pop()?;
                self.line(format_args!("I->g[{global_index}]->v.{t} = {v};"));
            }
            O::I32Const { value } => {
                let r = self.push('i');
                self.line(format_args!("{r} = {}u;", value as u32));
            }
            O::I64Const { value } => {
                let r = self.push('j');
                self.line(format_args!("{r} = {}ull;", value as u64));
            }
            O::F32Const { value } => {
                let r = self.push('f');
                self.line(format_args!("{r} = {};", float32(value.bits())));
            }
            O::F64Const { value } => {
                let r = self.push('d');
                self.line(format_args!("{r} = {};", float64(value.bits())));
            }
            O::MemorySize { .. } => {
                self.mem = true;
                let r = self.push('i');
                self.line(format_args!("{r} = M->pages;"));
            }
            O::MemoryGrow { .. } => {
                self.mem = true;
                let (v, _) = self.pop()?;
                let r = self.push('i');
                self.line(format_args!("{r} = tsn2_w_mem_grow(M, {v});"));
            }
            O::MemoryCopy { .. } => self.bulk("tsn2_w_mem_copy(I->m")?,
            O::MemoryFill { .. } => self.bulk("tsn2_w_mem_fill(I->m")?,
            O::MemoryInit { data_index: k, .. } => {
                if let Some(deps) = &mut self.deps { deps.insert(Dependency::Data(k)); }
                let w = &self.m.w;
                let h = format!("tsn2_w_mem_init(I->m, {w}_d{k}, I->ddrop[{k}] ? 0 : {w}_dn{k}");
                self.bulk(&h)?;
            }
            O::DataDrop { data_index } => self.line(format_args!("I->ddrop[{data_index}] = 1;")),
            O::TableInit { elem_index: k, table } => {
                if let Some(deps) = &mut self.deps { deps.insert(Dependency::Elem(k)); }
                let w = &self.m.w;
                let h = format!("tsn2_w_table_init(I, I->t[{table}], {w}_e{k}, I->edrop[{k}] ? 0 : {w}_en{k}");
                self.bulk(&h)?;
            }
            O::ElemDrop { elem_index } => self.line(format_args!("I->edrop[{elem_index}] = 1;")),
            O::TableCopy { dst_table, src_table } => {
                let h = format!("tsn2_w_table_copy(I->t[{dst_table}], I->t[{src_table}]");
                self.bulk(&h)?;
            }
            O::TableFill { table } => {
                let h = format!("tsn2_w_table_fill(I->t[{table}]");
                self.bulk(&h)?;
            }
            O::TableGet { table } => {
                let (i, _) = self.pop()?;
                let r = self.push('r');
                self.line(format_args!("{r} = *tsn2_w_elem(I->t[{table}], {i});"));
            }
            O::TableSet { table } => {
                let v = self.popn(2)?;
                self.line(format_args!("*tsn2_w_elem(I->t[{table}], {}) = {};", v[0].0, v[1].0));
            }
            O::TableGrow { table } => {
                let v = self.popn(2)?;
                let r = self.push('i');
                self.line(format_args!("{r} = tsn2_w_table_grow(I->t[{table}], {}, {});", v[1].0, v[0].0));
            }
            O::TableSize { table } => {
                let r = self.push('i');
                self.line(format_args!("{r} = I->t[{table}]->n;"));
            }
            O::RefNull { hty } if hty == HeapType::FUNC => {
                let r = self.push('r');
                self.line(format_args!("{r} = NULL;"));
            }
            O::RefIsNull => {
                let (v, _) = self.pop()?;
                let r = self.push('i');
                self.line(format_args!("{r} = !{v};"));
            }
            O::RefFunc { function_index } => {
                let r = self.push('r');
                self.line(format_args!("{r} = &I->fr[{function_index}];"));
            }
            op => self.simple(&op)?,
        }
        Ok(())
    }
    fn else_(&mut self) -> Res<()> {
        self.dead = None;
        let f = self.fr.last_mut().ok_or("a WebAssembly function (internal error: else)")?;
        f.k = FK::Else;
        let (h, p) = (f.height, f.p.clone());
        self.st.truncate(h);
        for t in p {
            self.push(t);
        }
        self.line(format_args!("}} else {{"));
        Ok(())
    }
    /// three operands, no result
    fn bulk(&mut self, head: &str) -> Res<()> {
        let a: String = self.popn(3)?.into_iter().map(|(v, _)| format!(", {v}")).collect();
        self.line(format_args!("{head}{a});"));
        Ok(())
    }
    /// The instructions that only compute, load or store: the C helper is named after the instruction (tsn2_wasm.h), and
    /// so are the types.
    fn simple(&mut self, op: &Operator) -> Res<()> {
        let n = op_name(op);
        let of = |s: &str| match s {
            "I32" => Some('i'),
            "I64" => Some('j'),
            "F32" => Some('f'),
            "F64" => Some('d'),
            _ => None,
        };
        let (Some(t), Some(rest)) = (n.get(..3).and_then(of), n.get(3..)) else { return Err(format!("the WebAssembly instruction {n}")) };
        if let Some(arg) = memarg(op) {
            self.mem = true;
            if rest.starts_with("Load") {
                let (a, _) = self.pop()?;
                let r = self.push(t);
                self.line(format_args!("{r} = tsn2_w_{n}(M, {a}, {arg}u);"));
            } else {
                let v = self.popn(2)?;
                self.line(format_args!("tsn2_w_{n}(M, {}, {arg}u, {});", v[0].0, v[1].0));
            }
            return Ok(());
        }
        const CMP: &[&str] = &["Eq", "Ne", "LtS", "LtU", "GtS", "GtU", "LeS", "LeU", "GeS", "GeU", "Lt", "Gt", "Le", "Ge"];
        const BIN: &[&str] = &["Add", "Sub", "Mul", "Div", "DivS", "DivU", "RemS", "RemU", "And", "Or", "Xor", "Shl", "ShrS", "ShrU", "Rotl", "Rotr", "Min", "Max", "Copysign"];
        const UN: &[&str] = &["Clz", "Ctz", "Popcnt", "Extend8S", "Extend16S", "Extend32S", "Abs", "Neg", "Ceil", "Floor", "Trunc", "Nearest", "Sqrt"];
        const CONV: &[&str] = &["WrapI64", "TruncF", "TruncSatF", "ExtendI32", "ConvertI", "DemoteF64", "PromoteF32", "ReinterpretF", "ReinterpretI"];
        let (args, res) = if rest == "Eqz" {
            (1, 'i')
        } else if CMP.contains(&rest) {
            (2, 'i')
        } else if BIN.contains(&rest) {
            (2, t)
        } else if UN.contains(&rest) || CONV.iter().any(|c| rest.starts_with(c)) {
            (1, t)
        } else {
            return Err(format!("the WebAssembly instruction {n}"));
        };
        let a: Vec<String> = self.popn(args)?.into_iter().map(|x| x.0).collect();
        let r = self.push(res);
        self.line(format_args!("{r} = tsn2_w_{n}({});", a.join(", ")));
        Ok(())
    }
}

/// The constant offset of a load or store.
fn memarg(op: &Operator) -> Option<u64> {
    use Operator::*;
    match op {
        I32Load { memarg } | I64Load { memarg } | F32Load { memarg } | F64Load { memarg } | I32Load8S { memarg } | I32Load8U { memarg } | I32Load16S { memarg } | I32Load16U { memarg } | I64Load8S { memarg } | I64Load8U { memarg } | I64Load16S { memarg } | I64Load16U { memarg } | I64Load32S { memarg } | I64Load32U { memarg } | I32Store { memarg } | I64Store { memarg } | F32Store { memarg } | F64Store { memarg } | I32Store8 { memarg } | I32Store16 { memarg } | I64Store8 { memarg } | I64Store16 { memarg } | I64Store32 { memarg } => Some(memarg.offset),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Two functions, the first calls the second. The memory starts with three bytes at offset zero.
    const FORWARD: &[u8] = &[
        0,97,115,109,1,0,0,0, 1,5,1,96,0,1,127, 3,3,2,0,0, 5,3,1,0,1,
        10,11,2,4,0,16,1,11,4,0,65,5,11, 11,9,1,0,65,0,11,3,1,2,3,
    ];

    #[test]
    fn wasm_parts_have_one_owner_and_only_needed_declarations() {
        let files = module(FORWARD, 1);
        assert_eq!(files.len(), 2);
        let root = &files[0].1;
        assert!(root.contains("_d0[] = {1,2,3,}") && root.contains("_reg(void)"));
        assert!(root.contains("_f0(TsnWI *I);") && root.contains("_f1(TsnWI *I);"));
        for (_, code) in &files[1..] {
            assert!(code.contains("visibility(\"hidden\")"));
            assert!(!code.contains("_d0") && !code.contains("_reg(") && !code.contains("TsnWFT"));
        }
        assert!(files[1].1.contains("_f0(TsnWI *I) {"));
        assert!(files[1].1.contains("_f1(TsnWI *I);"));
        assert!(root.contains("_f1(TsnWI *I) {"));
    }

    #[test]
    fn wasm_small_or_invalid_keeps_single_unit() {
        let original = module(FORWARD, 0);
        assert_eq!(original, module(FORWARD, 1_000_000));
        assert_eq!(original.len(), 1);
        assert!(original[0].1.contains("static uint32_t wasm"));
        let invalid = module(&FORWARD[..FORWARD.len() - 1], 1);
        assert_eq!(invalid.len(), 1);
        assert!(invalid[0].1.contains("TSN2_WASM_INVALID"));
    }
}
