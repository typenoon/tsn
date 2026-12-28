//! HIR: what the program says (docs/design-v2-ir.md §2). Built per module from the tsrs AST + checker; the only v2 stage that
//! touches the checker. Names are resolved to declaration identities, syntax sugar is removed, no representation is decided.
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_checker::{Checker, TypeFlags};
use tsrs_core::P;

#[path = "hir_exc.rs"]
mod exc;
use exc::fn_kind;
pub use exc::LineText;
#[path = "hir_node.rs"]
mod node;
#[path = "hir_npm.rs"]
mod npm_link;
#[path = "hir_cjs.rs"]
pub mod cjs;
#[path = "hir_cts.rs"]
mod cts;
#[path = "hir_modns.rs"]
pub mod modns;
#[path = "hir_meta.rs"]
mod meta;
pub(crate) use meta::{has_top_level_await, startup_activity};
pub use meta::file_url as meta_file_url;
#[path = "hir_tdz.rs"]
pub mod tdz;
#[path = "hir_args.rs"]
mod args;
#[path = "hir_class.rs"]
pub mod class;
pub use class::{ClassEK, MethodKind};
#[path = "hir_flow.rs"]
mod flow;
#[path = "hir_ns.rs"]
mod ns;
#[path = "hir_lib.rs"]
mod lib;
#[path = "hir_pattern.rs"]
pub mod pattern;
#[path = "hir_types.rs"]
mod types;
#[path = "hir_vars.rs"]
mod vars;
#[path = "hir_creq.rs"]
mod creq;
#[path = "hir_creq_value.rs"]
mod creq_value;
#[path = "hir_define.rs"]
mod define;
#[path = "hir_names.rs"]
mod names;
#[path = "hir_gwrite.rs"]
pub mod gwrite;
#[path = "hir_vm.rs"]
mod vm;
#[path = "hir_declpath.rs"]
pub mod declpath;
#[path = "hir_identity.rs"]
pub(crate) mod identity;
#[path = "hir_shared.rs"]
pub mod shared;
#[path = "hir_fnvar.rs"]
pub mod fnvar;
#[path = "hir_src.rs"]
pub mod src;
pub use pattern::Prim;

/// When enabled (only during `tsn audit`), attach source positions to binary/unary/literal/closure expressions too so
/// every LIR audit finding carries an exact `file:line:col`. Off during normal builds (zero codegen/cache impact).
pub static AUDIT_LOCS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Declaration identity: normalized file and lexical site, independent of byte offsets.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct DeclId(pub u64);

/// The checker type of an expression, reduced to what later stages may use as a hint (never as semantics).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HTy {
    Num,
    Str,
    Bool,
    Void,
    /// a BigInt (`bigint`, a BigInt literal type): FuncPred::big
    Big,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
    Typeof,
    BitNot,
    /// `++` / `--`: ToNumeric, then Number::add / BigInt::add of 1 (or subtract)
    Inc,
    Dec,
    /// ToNumeric (the old value of a postfix update)
    ToNumeric,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    Lt,
    Le,
    Gt,
    Ge,
    StrictEq,
    StrictNe,
    LooseEq,
    LooseNe,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    /// `v instanceof f` (InstanceofOperator)
    InstanceOf,
    /// `k in o` (HasProperty; TypeError when o is not an object)
    In,
}

#[derive(Clone, Debug)]
pub enum Builtin {
    ConsoleLog,
}

#[derive(Clone, Debug)]
pub enum Callee {
    /// a module-level function declaration, called directly
    Func(DeclId),
    Builtin(Builtin),
    /// any other value: [[Call]] at run time
    Value(Box<HExpr>),
    /// a `declare function __tsn2_xxx` of a lib file: a direct C call (src/nodelib.rs) with this many arguments
    /// (the declared parameter count; missing arguments are undefined)
    Native(String, u32),
    /// `o.m(...)` / `o[k](...)`: [[Get]] then [[Call]] with this = o
    Method(Box<HExpr>, Key),
}

/// Where a variable lives: a function-local (SSA in MIR) or a module variable (storage; read by functions of the module).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Var {
    Local(DeclId),
    Module(DeclId),
    /// a local captured by an inner function: lives in a heap cell shared with the closures
    Cell(DeclId),
}

/// A property key: a name known at compile time, or a computed value (ToPropertyKey at run time).
#[derive(Clone, Debug)]
pub enum Key {
    Name(String),
    Expr(Box<HExpr>),
}

/// Something that can be assigned: a variable or a property of an object.
#[derive(Clone, Debug)]
pub enum Place {
    Var(Var),
    Prop(Box<HExpr>, Key),
    /// `o.#x`: the object and the private name
    Priv(Box<HExpr>, Box<HExpr>),
    /// `super.k`: home object, key, receiver (this)
    Super(Box<HExpr>, Key, Box<HExpr>),
    /// a place whose value is checked when it is read (src/types.rs)
    Typed(Box<Place>, Box<super::types::TChk>),
}

#[derive(Clone, Debug)]
pub struct HExpr {
    pub k: EK,
    pub ty: HTy,
}

#[derive(Clone, Debug)]
pub enum EK {
    Num(f64),
    /// a BigInt literal (decimal digits)
    BigInt(String),
    Str(String),
    /// regular expression literal `/body/flags`: (body, flags); a new RegExp object per evaluation
    RegExp(String, String),
    Bool(bool),
    Undef,
    Null,
    Read(Var),
    /// `p = v`, or `p op= v` (the place's object and key are evaluated once)
    Assign(Place, Option<BinOp>, Box<HExpr>),
    /// `x++` / `--x`: ToNumber(x) ± 1 stored; value is the old (postfix) or new (prefix) number
    Update { place: Place, inc: bool, prefix: bool },
    /// `o.k` / `o[k]`
    Get(Box<HExpr>, Key),
    /// object literal: properties in source order (CreateDataProperty each)
    Object(Vec<(Key, HExpr)>),
    /// function expression / arrow: a new closure over the captured cells
    Func(Box<HFunc>),
    /// a module-level function declaration used as a value (one function object per declaration)
    FuncRef(DeclId),
    /// array literal (no holes / spreads in the slice)
    Array(Vec<HExpr>),
    /// the current function's this
    This,
    /// a name of the global object (src/globals.rs): [[Get]] on it
    Global(String),
    Unary(UnOp, Box<HExpr>),
    Bin(BinOp, Box<HExpr>, Box<HExpr>),
    /// `a && b` (and = true) / `a || b`: value of a or b, b evaluated only when needed
    Logical { and: bool, a: Box<HExpr>, b: Box<HExpr> },
    Nullish(Box<HExpr>, Box<HExpr>),
    Cond(Box<HExpr>, Box<HExpr>, Box<HExpr>),
    Call(Callee, Vec<HExpr>),
    /// template literal: string parts and expressions interleaved (`parts.len() == exprs.len() + 1`)
    Template(Vec<String>, Vec<HExpr>),
    Seq(Box<HExpr>, Box<HExpr>),
    /// `new f(args)`: [[Construct]] with newTarget = f; the text of the callee names it in the TypeError
    New(Box<HExpr>, Vec<HExpr>, String),
    /// `new.target` of the current function
    NewTarget,
    /// exceptions, generators, async (hir_exc.rs): `yield` / `yield*` (delegate); `await`; the source offset of the
    /// operations inside (for error locations)
    Yield(Option<Box<HExpr>>, bool),
    Await(Box<HExpr>),
    Loc(u32, Box<HExpr>),
    /// statements, then a value (lowering of classes and patterns)
    Block(Vec<HStmt>, Box<HExpr>),
    /// class operations (hir_class.rs)
    Class(ClassEK),
    /// a runtime primitive applied to its operands, evaluated in order (hir_pattern.rs)
    Prim(Prim, Vec<HExpr>),
    /// `p &&= v` (kind 0), `p ||= v` (1), `p ??= v` (2)
    LogicalAssign { place: Place, kind: u8, v: Box<HExpr> },
    /// [[Call]](f, this, args), evaluated in that order (optional calls)
    CallThis { f: Box<HExpr>, this: Box<HExpr>, args: Vec<HExpr> },
    /// a type fact's check point (src/types.rs)
    TypeChk(Box<HExpr>, Box<super::types::TChk>),
    /// data-driven dynamic module-graph evaluation (hir_meta.rs eval_graph; rt/tsn2_exc.h tsn2_eval_mods)
    EvalMods(Vec<ModStep>),
}

/// How one step of a dynamic module-evaluation graph runs (`tsn2_eval_mods`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum ModEvalKind {
    /// guarded module (`npm.guarded`): `func` checks and updates `flag` itself (`guard_init`)
    Guarded = 0,
    /// non-lib, non-guarded module: `flag` transitions `undefined -> true` or `[err]` (rethrown on repeat)
    Cached = 1,
    /// lib module, non-guarded: run once when `flag === undefined`
    Once = 2,
}

/// One module evaluation step in `EK::EvalMods` / `Op::EvalMods` / `LOp::EvalMods`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ModStep {
    pub flag: DeclId,
    pub func: DeclId,
    pub kind: ModEvalKind,
}

#[derive(Clone, Debug)]
pub enum HStmt {
    Let(Var, Option<HExpr>),
    Expr(HExpr),
    If(HExpr, Vec<HStmt>, Vec<HStmt>),
    /// `loop { if !cond break; body; step }` with `continue` going to step (for, while, do-while all lower here)
    /// `per_iter`: captured loop variables that get a fresh binding per iteration (for-let semantics)
    Loop { cond: Option<HExpr>, body: Vec<HStmt>, step: Option<HExpr>, test_first: bool, per_iter: Vec<DeclId> },
    /// create the cells of the captured variables declared in this scope (at scope entry: closures created before the
    /// declaration runs already share the cell)
    Cells(Vec<DeclId>),
    Return(Option<HExpr>),
    Break,
    Continue,
    Block(Vec<HStmt>),
    /// `switch`: the discriminant, then (test or default, body) in source order; bodies fall through
    Switch { disc: HExpr, cases: Vec<(Option<HExpr>, Vec<HStmt>)> },
    /// `l: body`; `is_loop`: the body is a loop (`continue l` continues it)
    Labeled { label: String, body: Vec<HStmt>, is_loop: bool },
    BreakLabel(String),
    ContinueLabel(String),
    /// `throw e` (source offset of the statement)
    Throw(HExpr, u32),
    /// `try { body } catch (v) { handler } finally { fin }`
    Try { body: Vec<HStmt>, catch: Option<(Option<Var>, Vec<HStmt>)>, finally: Option<Vec<HStmt>> },
}

/// Generators and async functions suspend (their body runs as a state machine).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GenKind {
    #[default]
    None,
    Generator,
    Async,
    AsyncGen,
}

/// What a function is: decides its `this` binding and whether it has a [[Construct]] entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FnKind {
    /// function declaration / expression: [[Call]] and [[Construct]]
    Normal,
    /// arrow: lexical this, not a constructor
    Arrow,
    /// object-literal / class method, accessor: not a constructor
    Method,
    /// a module's init function
    Init,
    /// class constructors ([[Call]] throws): base, derived with a body (this bound by super()), derived without one
    /// (forwards its arguments to the parent)
    ClassBase,
    ClassDerived,
    ClassDerivedDefault,
}

impl FnKind {
    /// has a [[Construct]] entry
    pub fn constructs(self) -> bool {
        matches!(self, FnKind::Normal | FnKind::ClassBase | FnKind::ClassDerived | FnKind::ClassDerivedDefault)
    }
}

#[derive(Clone, Debug)]
pub struct HFunc {
    pub id: DeclId,
    pub kind: FnKind,
    /// constructors: how many own keys an instance is expected to get (`this.k = …` in the body): inline-capacity hint only
    pub inst_hint: u32,
    /// the function object's `length` and what else its object says (hir_args.rs fn_word)
    pub length: u32,
    pub name: String,
    /// positional parameters; with `rest`, the last one receives the array of the remaining arguments
    pub params: Vec<Var>,
    pub rest: bool,
    pub body: Vec<HStmt>,
    /// cells of enclosing functions this function (or a function nested in it) uses, in DeclId order (= env layout)
    pub captures: Vec<DeclId>,
    /// generator / async function (hir_exc.rs): suspends
    pub gk: GenKind,
}

#[derive(Debug, Default)]
pub struct Module {
    pub path: String,
    pub funcs: Vec<HFunc>,
    /// module top-level statements, run once (the module's init function)
    pub init: Vec<HStmt>,
    /// initial values of assigned function declarations, stored before any module runs (hir_fnvar.rs)
    pub hoisted: Vec<HStmt>,
    /// functions other modules need too, and the module each belongs to (hir_shared.rs)
    pub shared: Vec<(String, HFunc)>,
    /// globals of lib modules this module reads directly (hir_gwrite.rs)
    pub bound: FxHashSet<&'static str>,
    pub module_vars: Vec<DeclId>,
    /// the module's lexical bindings (top-level let / const / class, `export default <expr>`) and their "initialized"
    /// flags: before its declaration runs, Node throws on an access (static modules of import cycles: modeval.rs)
    pub lexical: FxHashSet<DeclId>,
    /// source locations used by error reports: offset → (line, column, line text as Node shows it)
    pub locs: std::collections::BTreeMap<u32, (u32, u32, LineText)>,
    /// calls / `new` by location: the callee as V8 prints it in "x is not a function"
    pub callees: std::collections::BTreeMap<u32, String>,
    /// the module's file URL (Node's error header) and whether it is an ES module (microtask order at startup)
    pub url: String,
    pub esm: bool,
    /// the module init function awaits (top-level await)
    pub init_async: bool,
    /// function source text (hir_src.rs): the module's blob and its functions' spans
    pub src: Option<src::Blob>,
    pub fsrc: Vec<src::FnSrc>,
    /// the functions' declaration paths (AGO hints: hir_declpath.rs)
    pub decls: Vec<declpath::DeclPath>,
}

pub type Res<T> = Result<T, String>;

pub struct Lower<'c> {
    c: &'c mut Checker,
    file: P<SourceFile>,
    /// declarations that are module variables (top-level let/const/var) of any module of the program
    /// the last link of the chain of a `delete a?.b.c` being lowered: it deletes, and a short-circuit of that chain gives true (hir_flow.rs)
    chain_del: Option<P<Node>>,
    module_vars: &'c FxHashSet<DeclId>,
    cts_imports: FxHashMap<P<Node>, cts::Import>,
    /// module-level function declarations of any module of the program
    module_funcs: &'c FxHashSet<DeclId>,
    /// locals captured by an inner function (they become cells)
    captured: FxHashSet<DeclId>,
    /// functions owning the `arguments` object some reference uses (hir_args.rs)
    args_users: FxHashMap<DeclId, bool>,
    /// functions whose `arguments` object is elided in favor of direct reads / apply on the rest array (hir_args.rs)
    args_elide: FxHashMap<DeclId, bool>,
    /// sloppy functions materializing `arguments` whose formal parameters stay linked to `arguments[i]`
    args_mapped: FxHashMap<DeclId, Vec<(u32, DeclId)>>,
    /// per function (by its DeclId): the enclosing functions' cells it uses
    fn_captures: FxHashMap<DeclId, Vec<DeclId>>,
    /// Constructor and nested arrows that execute its instance initializers at super().
    super_inits: Vec<Vec<DeclId>>,
    in_func: bool,
    /// error-report locations met so far (hir_exc.rs)
    locs: std::collections::BTreeMap<u32, (u32, u32, LineText)>,
    callees: std::collections::BTreeMap<u32, String>,
    /// the built-in modules' implementations (hir_node.rs)
    node: super::nodelib::Lib,
    /// the modules Node's resolution loads (npm.rs, hir_npm.rs)
    npm: std::sync::Arc<super::npm::Modules>,
    /// JavaScript modules' exports by name (hir_npm.rs)
    export_cache: npm_link::ExportCache,
    /// other modules' lexical bindings read through an import cycle (hir_tdz.rs)
    tdz: &'c FxHashMap<DeclId, tdz::Flag>,
    /// functions lowered from source, by node (hir_src.rs)
    fsrc: Vec<(DeclId, P<Node>)>,
    /// do this file's types give facts (hir_types.rs; None: not asked yet)
    types: Option<bool>,
    shared: shared::Shared,
    bound: FxHashSet<&'static str>,
    /// this file is the generated module of node:vm's scripts (hir_vm.rs)
    vm: bool,
}

/// The name of a file in identities (declaration ids, unit names): where it is under the lib directory for the compiler's
/// own files, and its path from the project's directory for every other. Not the absolute path: the generated C is the same
/// wherever tsn is installed and wherever the project is (tools/v2-detc.sh --move).
pub fn id_file(file: &str) -> std::borrow::Cow<'_, str> {
    let Some((libs, proj)) = ID_ROOTS.get() else { return std::borrow::Cow::Borrowed(file) };
    for l in libs {
        if let Some(r) = file.strip_prefix(l.as_str()) {
            return std::borrow::Cow::Owned(format!("<tsn lib>/{r}"));
        }
    }
    // (the directory as the command line named it, or what it is a link to: whichever the file's name is under)
    let proj = proj.iter().find(|p| file.strip_prefix(p.as_str()).is_some_and(|r| r.starts_with('/'))).unwrap_or(&proj[0]);
    if !file.starts_with('/') || !proj.starts_with('/') {
        return std::borrow::Cow::Borrowed(file);
    }
    let a: Vec<&str> = proj.split('/').filter(|x| !x.is_empty()).collect();
    let b: Vec<&str> = file.split('/').filter(|x| !x.is_empty()).collect();
    let n = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut r = String::from("<project>");
    for _ in n..a.len() {
        r.push_str("/..");
    }
    for x in &b[n..] {
        r.push('/');
        r.push_str(x);
    }
    std::borrow::Cow::Owned(r)
}
/// `file` below the compiler's lib directory: its path from there.
pub fn lib_rel(file: &str) -> Option<&str> {
    let (libs, _) = ID_ROOTS.get()?;
    libs.iter().find_map(|l| file.strip_prefix(l.as_str()))
}
static ID_ROOTS: std::sync::OnceLock<(Vec<String>, Vec<String>)> = std::sync::OnceLock::new();
/// Sets what `id_file` names files by: the lib directory (TSN_LIB; as given and canonical) and the project's directory.
pub fn set_id_roots(project_dir: &str) {
    let raw = crate::nodelib::lib_base_dir();
    let canon = std::fs::canonicalize(&raw).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| raw.clone());
    let mut libs = vec![format!("{canon}/")];
    if raw != canon {
        libs.push(format!("{raw}/"));
    }
    let given = project_dir.trim_end_matches('/').to_string();
    let mut proj = vec![given.clone()];
    if let Ok(c) = std::fs::canonicalize(project_dir).map(|p| p.to_string_lossy().into_owned())
        && c != given
    {
        proj.push(c);
    }
    let _ = ID_ROOTS.set((libs, proj));
}

pub fn decl_id(file: &str, n: P<Node>) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(&crate::hir::identity::key(n).to_le_bytes());
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The identity of the `this` binding of a non-arrow function (a variable: arrows capture it like any other).
pub fn this_id(file: &str, f: P<Node>) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(crate::hir::id_file(file).as_bytes()).field(&crate::hir::identity::key(f).to_le_bytes()).field(b"<this>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The function whose `this` a `this` at `n` refers to: the nearest enclosing non-arrow function (None: module level).
pub fn this_owner(n: P<Node>) -> Option<P<Node>> {
    let mut f = tsrs_ast::get_containing_function(n);
    while let Some(x) = f {
        if x.kind() != Kind::ArrowFunction {
            return Some(x);
        }
        f = tsrs_ast::get_containing_function(x);
    }
    None
}

/// The module init function's identity.
pub fn init_id(path: &str) -> DeclId {
    let mut h = crate::driver::Fnv::new();
    h.field(id_file(path).as_bytes()).field(b"<init>");
    DeclId(u64::from_str_radix(&h.hex()[..16], 16).unwrap_or(0))
}

/// The module-level declarations of every module of the program: imports name them across files.
#[derive(Default)]
pub struct Globals {
    pub vars: FxHashSet<DeclId>,
    pub funcs: FxHashSet<DeclId>,
    /// the built-in modules' implementations (src/nodelib.rs)
    pub node: super::nodelib::Lib,
    /// the modules Node's resolution loads (npm packages; src/npm.rs)
    pub npm: std::sync::Arc<super::npm::Modules>,
    /// Modules exposed to early reads through import cycles and their initialization flags.
    pub cyclic: std::sync::Arc<FxHashSet<String>>,
    pub tdz: FxHashMap<DeclId, tdz::Flag>,
    /// CommonJS import statement -> exporting module's assignment snapshot.
    pub(crate) cts_sources: FxHashMap<P<Node>, DeclId>,
}

/// Add one module's top-level variables and function declarations to `g`; returns its variables in source order.
pub fn collect_globals(c: &mut Checker, file: P<SourceFile>, g: &mut Globals) -> Vec<DeclId> {
    let path = file.file_name();
    let mut vars = Vec::new();
    let assigned = fnvar::assigned(file);
    // a built-in module's implementation: the exports object require() returns (hir_cjs.rs)
    if super::nodelib::is_lib_file(file) {
        let id = cjs::builtin_obj_id(path);
        g.vars.insert(id);
        vars.push(id);
    }
    // a CommonJS file: the wrapper's bindings, the ESM export snapshot, the JSON files it holds (hir_cjs.rs)
    for id in cjs::cjs_vars(file, &g.npm) {
        g.vars.insert(id);
        vars.push(id);
    }
    for site in flow::template_sites(file) {
        let id = flow::template_site_id(path, site);
        g.vars.insert(id);
        vars.push(id);
    }
    for &s in file.as_node().statements() {
        if s.kind() == Kind::VariableStatement {
            for d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                for b in pattern::binding_decls(*d) {
                    let id = decl_id(path, b);
                    g.vars.insert(id);
                    vars.push(id);
                }
            }
        }
        if s.kind() == Kind::FunctionDeclaration && s.body().is_some() {
            let id = decl_id(path, s);
            if assigned.contains(&id) {
                g.vars.insert(id);
                vars.push(id);
            } else {
                g.funcs.insert(id);
            }
        }
        if s.kind() == Kind::ImportDeclaration && let Some(id) = cts::source(c, g, file, s) {
            g.cts_sources.insert(s, id);
            let slot = decl_id(path, s);
            g.vars.insert(slot);
            vars.push(slot);
        }
        // Export expressions have storage identified by the statement itself.
        if s.kind() == Kind::ClassDeclaration || ns::ns_global(s) || (s.kind() == Kind::ExportAssignment && export_has_storage(c, s, &g.npm)) {
            let id = decl_id(path, s);
            g.vars.insert(id);
            vars.push(id);
        }
    }
    // a `var` inside a block / loop / try of the module's top level that a function of the file names: a module variable
    // like the ones declared by top-level statements (a module-level function has no cells to capture it through)
    for b in vars::nested_module_vars(file) {
        let id = decl_id(path, b);
        if g.vars.insert(id) {
            vars.push(id);
        }
    }
    tdz::collect(file, g, &mut vars);
    vars
}

/// Only a real assignment in a .cts implementation defines this snapshot.
/// A declaration file's export= (possibly inherited through a star) does not.
fn cts_assignment(file: P<SourceFile>) -> Option<P<Node>> {
    if file.is_declaration_file() || !file.file_name().ends_with(".cts") {
        return None;
    }
    file.as_node().statements().iter().copied().find(|s| {
        s.kind() == Kind::ExportAssignment && s.as_export_assignment().is_export_equals()
    })
}

/// Lower one module. `g` holds the module-level declarations of the whole program (see collect_globals).
pub fn lower_module(c: &mut Checker, file: P<SourceFile>, g: &Globals, module_vars: Vec<DeclId>) -> Res<Module> {
    let mut l = Lower {
        cts_imports: Default::default(),
        c,
        file,
        module_vars: &g.vars,
        chain_del: None,
        module_funcs: &g.funcs,
        captured: FxHashSet::default(),
        args_users: FxHashMap::default(),
        args_elide: FxHashMap::default(),
        args_mapped: FxHashMap::default(),
        fn_captures: FxHashMap::default(),
        super_inits: Vec::new(),
        in_func: false,
        locs: Default::default(),
        callees: Default::default(),
        node: g.node.clone(),
        npm: g.npm.clone(),
        export_cache: Default::default(),
        tdz: &g.tdz,
        fsrc: Vec::new(),
        types: None,
        shared: Default::default(),
        bound: Default::default(),
        vm: crate::vmscripts::is_script_file(file.file_name()),
    };
    // Module variables have storage from the start. Initialization checks use separate flags.
    let mut m = Module { path: file.file_name().to_string(), module_vars, ..Default::default() };
    m.lexical = tdz::lexical_ids(file, g);
    let mut stack = vec![init_id(file.file_name())];
    l.scan_captures(file.as_node(), &mut stack);
    // Field initializers are scanned in the constructor, possibly after its body. Forward
    // its incoming cells (including private names and computed keys) to their actual site.
    for path in std::mem::take(&mut l.super_inits) {
        let ctor = path[0];
        for d in l.fn_captures.get(&ctor).cloned().unwrap_or_default() {
            l.capture(ctor, d, &path);
        }
    }
    l.template_objects(&mut m.init);
    l.json_imports(&mut m.init)?;
    // the module is the var scope of its top-level statements (hir_vars.rs)
    l.var_cells(file.as_node().statements(), &mut m.init);
    // tsc emits module.exports = expr at the end of the CommonJS body.
    // ES export default expressions still run at their source position.
    let mut cts_sites = Vec::new();
    let last = cts_assignment(file);
    for s in file.as_node().statements().iter().copied().filter(|s| Some(*s) != last).chain(last) {
        match s.kind() {
            Kind::ImportDeclaration if let Some(&source) = g.cts_sources.get(&s) => {
                cts_sites.push((m.init.len(), s, source));
            }
            // overload signatures and `declare function` (natives) run nothing
            Kind::FunctionDeclaration if s.body().is_none() => {}
            Kind::FunctionDeclaration => {
                match super::collect::guard(|| Lower::at(file, s), || l.func(s, None)) {
                    Ok(f) => l.module_func(s, f, &mut m),
                    Err(e) => super::collect::recover(Err(e))?,
                }
            }
            _ => {
                let mut out = Vec::new();
                super::collect::recover(super::collect::guard(|| Lower::at(file, s), || l.stmt(s, &mut out)))?;
                m.init.extend(out);
                // Variable declarations set each flag as the binding is written.
                if matches!(s.kind(), Kind::ClassDeclaration | Kind::ExportAssignment) {
                    l.tdz_mark(l.decl(s), &mut m.init);
                }
            }
        }
    }
    l.init_cts_imports(&mut m, cts_sites)?;
    if g.npm.is_cjs(file) {
        m.funcs.extend(l.cjs_funcs()?);
    }
    l.guard_init(&mut m);
    exc::finish_module(&mut l, &mut m);
    src::finish(&mut l, &mut m);
    m.shared = l.take_shared();
    m.bound = std::mem::take(&mut l.bound);
    Ok(m)
}

/// `export default x` evaluates x here, even when it is imported. The checker
/// follows aliases to determine whether there is a source value. The initializer
/// still evaluates the original expression so intermediate snapshots are honored.
/// `export {x as default}` is an ExportDeclaration and keeps its live binding.
fn export_has_storage(c: &mut Checker, n: P<Node>, npm: &crate::npm::Modules) -> bool {
    if n.as_export_assignment().is_export_equals() { return true; }
    let Some(x) = n.expression().filter(|e| e.kind() == Kind::Identifier) else { return true };
    let Some(mut sym) = c.get_symbol_at_location_exported(x) else { return global_constant(x.text()).is_some() };
    if node::type_only_alias(c, sym) { return false; }
    // A type-only import can share its name with a local runtime binding.
    if node::alias_without_value(sym) {
        let binding = sym;
        sym = node::value_target(c, sym);
        // A .d.ts has no storage, but an import backed by JavaScript can
        // still supply a value. The expression here owns the snapshot.
        if sym.flags().intersects(tsrs_ast::SymbolFlags::Value)
            && vars::value_decl(sym).and_then(tsrs_ast::get_source_file_of_node).is_some_and(|f| f.is_declaration_file())
            && node::imports_esm(c, npm, binding)
        {
            return true;
        }
    } else if global_constant(x.text()).is_some() {
        return true;
    }
    // Leave declaration-only bindings (including built-in stubs) to the linker.
    let Some(d) = vars::value_decl(sym) else { return false };
    matches!(d.kind(), Kind::VariableDeclaration | Kind::BindingElement | Kind::FunctionDeclaration
        | Kind::ClassDeclaration | Kind::ExportAssignment | Kind::SourceFile)
        && vars::has_storage(d)
        && tsrs_ast::get_source_file_of_node(d).is_some_and(|f| !f.is_declaration_file())
}

fn global_constant(name: &str) -> Option<EK> {
    match name {
        "undefined" => Some(EK::Undef),
        "NaN" => Some(EK::Num(f64::NAN)),
        "Infinity" => Some(EK::Num(f64::INFINITY)),
        _ => None,
    }
}

fn is_fn(k: Kind) -> bool {
    matches!(k, Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ArrowFunction | Kind::MethodDeclaration | Kind::Constructor | Kind::GetAccessor | Kind::SetAccessor)
}

impl<'c> Lower<'c> {
    fn decl(&self, n: P<Node>) -> DeclId {
        decl_id(self.file.file_name(), n)
    }

    fn at(file: P<SourceFile>, n: P<Node>) -> String {
        let (line, col) = line_col(file.text(), n.pos().source_offset().unwrap_or(0) as usize);
        format!("{}:{}:{}", file.file_name(), line, col)
    }

    fn err<T>(&self, n: P<Node>, what: &str) -> Res<T> {
        let (line, col) = line_col(self.file.text(), n.pos().source_offset().unwrap_or(0) as usize);
        // the name is part of the message (collect mode tallies by reason; the name is kept out of the reason with " — ")
        let name = if n.kind() == Kind::Identifier { format!(" — {}", n.text()) } else { String::new() };
        Err(format!("{}:{}:{}: v2: {what} not supported yet ({:?}){name}", self.file.file_name(), line, col, n.kind()))
    }

    /// Which locals are captured by inner functions, and which enclosing cells each function uses (before lowering, so a
    /// variable's storage is known at its declaration).
    fn scan_captures(&mut self, n: P<Node>, stack: &mut Vec<DeclId>) {
        let is_f = is_fn(n.kind());
        if is_f {
            stack.push(self.decl(n));
        }
        let skip_name = |p: P<Node>| match p.kind() {
            Kind::PropertyAccessExpression => Some(p.as_property_access_expression().name),
            Kind::PropertyAssignment | Kind::PropertySignature | Kind::MethodDeclaration => p.name(),
            // (`new.target`: the checker gives `target` the symbol of the function or class)
            Kind::MetaProperty => Some(n),
            _ => None,
        };
        // a name of a node:vm script's context reads the script's parameter (hir_vm.rs)
        if n.kind() == Kind::Identifier
            && !n.parent().is_some_and(|p| skip_name(p) == Some(n))
            && let Some(f) = self.vm_free(n)
        {
            for p in f.parameters() {
                self.capture(self.decl(f), self.decl(*p), stack);
            }
        } else if n.kind() == Kind::Identifier
            && !n.parent().is_some_and(|p| skip_name(p) == Some(n))
            && let Some(sym) = self.value_symbol(n)
            && let Some(d) = vars::value_decl(sym)
            // an exported namespace variable / enum member is a property of the namespace / enum binding
            && let d = ns::ns_holder(d).map(ns::ns_binding).unwrap_or(d)
            && tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.file_name() == self.file.file_name())
            && matches!(d.kind(), Kind::VariableDeclaration | Kind::Parameter | Kind::BindingElement | Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ClassDeclaration | Kind::ClassExpression | Kind::EnumDeclaration | Kind::ModuleDeclaration)
            && !self.module_vars.contains(&self.decl(d))
            && !self.module_funcs.contains(&self.decl(d))
            && vars::has_storage(d)
            && super::nodelib::native_name(d).is_none()
        {
            // the owner of a declaration outside any function is the module init function (bottom of the stack)
            let owner = match tsrs_ast::get_containing_function(d) {
                Some(f) => self.decl(f),
                None => init_id(self.file.file_name()),
            };
            let did = self.decl(d);
            if let Some(pos) = stack.iter().position(|&f| f == owner)
                && pos + 1 < stack.len()
            {
                self.captured.insert(did);
                for &f in &stack[pos + 1..] {
                    let v = self.fn_captures.entry(f).or_default();
                    if !v.contains(&did) {
                        v.push(did);
                    }
                }
            }
        }
        if n.kind() == Kind::ThisKeyword
            && let Some((f, _)) = self.vm_this(n)
        {
            for p in f.parameters() {
                self.capture(self.decl(f), self.decl(*p), stack);
            }
        }
        self.scan_this(n, stack);
        self.scan_args(n, stack);
        // instance field initializers run in the constructor
        let in_ctor = n.kind() == Kind::PropertyDeclaration && !tsrs_ast::has_static_modifier(n) && n.parent().is_some_and(|c| matches!(c.kind(), Kind::ClassDeclaration | Kind::ClassExpression));
        if in_ctor {
            stack.push(class::ctor_ids(self.file.file_name(), n.parent().unwrap()).0);
        }
        let mut kids = Vec::new();
        n.for_each_child(&mut |c| {
            kids.push(c);
            false
        });
        for c in kids {
            self.scan_captures(c, stack);
        }
        if is_f || in_ctor {
            stack.pop();
        }
    }

    /// A function declaration / expression / arrow. `inferred` = the name given by its binding (`const f = () => …`).
    fn func(&mut self, n: P<Node>, inferred: Option<&str>) -> Res<HFunc> {
        let name = n
            .name()
            .filter(|x| matches!(x.kind(), Kind::Identifier | Kind::StringLiteral | Kind::NumericLiteral | Kind::PrivateIdentifier | Kind::NoSubstitutionTemplateLiteral))
            .map(|x| x.text().to_string())
            .or(inferred.map(|s| s.to_string()))
            .unwrap_or_default();
        let (params, prologue, rest) = { let ps = self.params_full(n)?; self.with_arguments(n, ps)? };
        let was = std::mem::replace(&mut self.in_func, true);
        let mut body = Vec::new();
        let kind = match n.kind() {
            Kind::ArrowFunction => FnKind::Arrow,
            Kind::FunctionDeclaration | Kind::FunctionExpression => FnKind::Normal,
            _ => FnKind::Method,
        };
        let tid = this_id(self.file.file_name(), n);
        if kind != FnKind::Arrow && self.captured.contains(&tid) {
            // `this` used by an arrow inside: the binding lives in a cell
            body.push(HStmt::Cells(vec![tid]));
            body.push(HStmt::Let(Var::Cell(tid), Some(HExpr { k: EK::This, ty: HTy::Other })));
        }
        body.extend(prologue);
        let inst_hint = if kind == FnKind::Normal { this_keys(n).len() as u32 } else { 0 };
        match n.body() {
            Some(b) if b.kind() == Kind::Block => {
                self.var_cells(b.statements(), &mut body);
                self.scope_prelude(b.statements(), &mut body)?;
                self.emit_mapped_args(n, &mut body);
                for &s in b.statements() {
                    if s.kind() != Kind::FunctionDeclaration {
                        let file = self.file;
                        super::collect::recover(super::collect::guard(|| Self::at(file, s), || self.stmt(s, &mut body)))?;
                    }
                }
            }
            Some(e) => {
                let r = self.expr(e)?;
                let r = self.ret_chk(n, r, e);
                body.push(HStmt::Return(Some(r)));
            }
            None => {}
        }
        self.in_func = was;
        let id = self.decl(n);
        self.note_src(id, n);
        let mut captures = self.fn_captures.get(&id).cloned().unwrap_or_default();
        captures.sort();
        if self.module_funcs.contains(&id) && !captures.is_empty() {
            // a module-level function has one function object without cells (`FuncObj`)
            return self.err(n, "internal error: a module-level function that captures a variable is");
        }
        let gk = fn_kind(n);
        // generators and async functions are not constructors
        let kind = if gk != GenKind::None && kind == FnKind::Normal { FnKind::Method } else { kind };
        Ok(HFunc { id, kind, inst_hint, length: self.fn_word(n), name, params, rest, body, captures, gk })
    }

    /// A statement list (function body or block): cells of its captured declarations first, then its function
    /// declarations (hoisted: callable before their text), then the statements.
    fn stmt_list(&mut self, list: &[P<Node>], out: &mut Vec<HStmt>) -> Res<()> {
        self.scope_prelude(list, out)?;
        for &s in list {
            if s.kind() != Kind::FunctionDeclaration {
                {
                    let file = self.file;
                    super::collect::recover(super::collect::guard(|| Self::at(file, s), || self.stmt(s, out)))?;
                }
            }
        }
        Ok(())
    }

    /// Storage declaration node for a `FunctionDeclaration` `s`: when `s` is at the top level of a function body that
    /// already binds `s`'s name (e.g. a formal parameter `a` shadowed/overwritten by hoisted `function a() {}`), shares that binding.
    fn fn_decl_binding(&mut self, s: P<Node>) -> P<Node> {
        if s.kind() == Kind::FunctionDeclaration
            && let Some(b) = s.parent().filter(|b| b.kind() == Kind::Block)
            && let Some(f) = b.parent().filter(|f| is_fn(f.kind()))
            && let Some(name) = s.name().filter(|x| x.kind() == Kind::Identifier)
            && let Some(sym) = b
                .locals()
                .and_then(|t| t.get().get(name.text()))
                .or_else(|| f.locals().and_then(|t| t.get().get(name.text())))
            && let Some(v) = vars::value_decl(sym)
            && v != s
            && tsrs_ast::get_source_file_of_node(v).is_some_and(|sf| sf.file_name() == self.file.file_name())
            && matches!(v.kind(), Kind::Parameter | Kind::VariableDeclaration | Kind::BindingElement | Kind::FunctionDeclaration)
        {
            return v;
        }
        s
    }

    /// The start of a scope: cells of its captured declarations, then its hoisted function declarations.
    fn scope_prelude(&mut self, list: &[P<Node>], out: &mut Vec<HStmt>) -> Res<()> {
        let mut cells = Vec::new();
        let mut hoisted = Vec::new();
        for &s in list {
            match s.kind() {
                // a namespace / enum binding is a hoisted `var` (merged declarations: the first one)
                Kind::EnumDeclaration | Kind::ModuleDeclaration if ns::ns_runs(s) && ns::ns_binding(s) == s => {
                    let id = self.decl(s);
                    if self.captured.contains(&id) {
                        cells.push(id);
                    } else {
                        hoisted.push(id);
                    }
                }
                // `var`: function scoped, its cell is made by `var_cells` (hir_vars.rs)
                Kind::VariableStatement if !vars::is_var_list(s.as_variable_statement().declaration_list) => {
                    for &d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                        for b in pattern::binding_decls(d) {
                            let id = self.decl(b);
                            if self.captured.contains(&id) {
                                cells.push(id);
                            }
                        }
                    }
                }
                Kind::FunctionDeclaration => {
                    let b = self.fn_decl_binding(s);
                    if b == s {
                        let id = self.decl(s);
                        if self.captured.contains(&id) && !cells.contains(&id) {
                            cells.push(id);
                        }
                    }
                }
                Kind::ClassDeclaration => {
                    let id = self.decl(s);
                    if self.captured.contains(&id) {
                        cells.push(id);
                    }
                }
                _ => {}
            }
        }
        if !cells.is_empty() {
            out.push(HStmt::Cells(cells));
        }
        for id in hoisted {
            let v = self.var_of(id);
            out.push(HStmt::Let(v, Some(HExpr { k: EK::Undef, ty: HTy::Void })));
        }
        for &s in list {
            if s.kind() == Kind::FunctionDeclaration && s.body().is_some() {
                let file = self.file;
                let f = match super::collect::guard(|| Self::at(file, s), || self.func(s, None)) {
                    Ok(f) => f,
                    Err(e) => {
                        super::collect::recover(Err(e))?;
                        continue;
                    }
                };
                let b = self.fn_decl_binding(s);
                let v = self.var_of(self.decl(b));
                out.push(HStmt::Let(v, Some(HExpr { k: EK::Func(Box::new(f)), ty: HTy::Other })));
            }
        }
        Ok(())
    }

    fn var_of(&self, id: DeclId) -> Var {
        if self.module_vars.contains(&id) {
            Var::Module(id)
        } else if self.captured.contains(&id) {
            Var::Cell(id)
        } else {
            Var::Local(id)
        }
    }

    fn block(&mut self, n: P<Node>) -> Res<Vec<HStmt>> {
        let mut out = Vec::new();
        self.stmt(n, &mut out)?;
        Ok(out)
    }

    fn stmt(&mut self, n: P<Node>, out: &mut Vec<HStmt>) -> Res<()> {
        match n.kind() {
            Kind::Block => {
                let mut b = Vec::new();
                self.stmt_list(n.statements(), &mut b)?;
                out.push(HStmt::Block(b));
            }
            Kind::EmptyStatement | Kind::DebuggerStatement => {} // `debugger`: nothing without a debugger attached
            // types only: nothing at run time
            // (JSDoc `@typedef` / `@callback` / `@import` in JavaScript files: types only)
            Kind::TypeAliasDeclaration | Kind::InterfaceDeclaration | Kind::JSTypeAliasDeclaration | Kind::JSImportDeclaration => {}
            // `export {}` with nothing exported: only makes the file a module
            // imports and export lists run nothing here: bindings resolve to the exporting module's storage, and the
            // driver runs dependencies' init functions first (ESM evaluation order)
            Kind::ImportDeclaration => {}
            Kind::ExportAssignment if !self.module_vars.contains(&self.decl(n)) => {}
            Kind::ExportAssignment => {
                let x = n.expression().unwrap();
                let name = if n.as_export_assignment().is_export_equals() { None } else { Some("default") };
                let e = match x.kind() {
                    // NamedEvaluation: an anonymous function / class exported by default is named "default"
                    Kind::ArrowFunction | Kind::FunctionExpression => HExpr { k: EK::Func(Box::new(self.func(x, name)?)), ty: HTy::Other },
                    _ => self.expr(x)?,
                };
                out.push(HStmt::Let(Var::Module(self.decl(n)), Some(e)));
            }
            // (`export * as ns from "m"` too: a binding of the other module's namespace)
            Kind::ExportDeclaration if n.as_export_declaration().export_clause.is_none_or(|c| matches!(c.kind(), Kind::NamedExports | Kind::NamespaceExport)) => {}
            Kind::ExpressionStatement => {
                let e = self.expr(n.as_expression_statement().expression)?;
                out.push(HStmt::Expr(e));
            }
            Kind::VariableStatement => self.var_list(n.as_variable_statement().declaration_list, out)?,
            Kind::IfStatement => {
                let i = n.as_if_statement();
                let c = self.expr(i.expression)?;
                let t = self.block(i.then_statement)?;
                let e = match i.else_statement {
                    Some(e) => self.block(e)?,
                    None => Vec::new(),
                };
                out.push(HStmt::If(c, t, e));
            }
            Kind::WhileStatement => {
                let c = self.expr(n.as_while_statement().expression)?;
                let body = self.block(n.statement())?;
                out.push(HStmt::Loop { cond: Some(c), body, step: None, test_first: true, per_iter: vec![] });
            }
            Kind::DoStatement => {
                let c = self.expr(n.as_do_statement().expression)?;
                let body = self.block(n.statement())?;
                out.push(HStmt::Loop { cond: Some(c), body, step: None, test_first: false, per_iter: vec![] });
            }
            Kind::ForStatement => {
                let f = n.as_for_statement();
                let mut init = Vec::new();
                let mut per_iter = Vec::new();
                if let Some(i) = f.initializer {
                    if i.kind() == Kind::VariableDeclarationList {
                        // captured let/const loop variables: a cell per iteration (CreatePerIterationEnvironment)
                        for &d in i.as_variable_declaration_list().declarations.nodes() {
                            for b in pattern::binding_decls(d) {
                                let id = self.decl(b);
                                if self.captured.contains(&id) {
                                    per_iter.push(id);
                                }
                            }
                        }
                        if vars::is_var_list(i) {
                            per_iter.clear(); // `var`: one binding for the function (its cell: `var_cells`)
                        }
                        if !per_iter.is_empty() {
                            init.push(HStmt::Cells(per_iter.clone()));
                        }
                        self.var_list(i, &mut init)?;
                    } else {
                        init.push(HStmt::Expr(self.expr(i)?));
                    }
                }
                let cond = f.condition.map(|c| self.expr(c)).transpose()?;
                let step = f.incrementor.map(|c| self.expr(c)).transpose()?;
                let body = self.block(n.statement())?;
                init.push(HStmt::Loop { cond, body, step, test_first: true, per_iter });
                out.push(HStmt::Block(init));
            }
            Kind::ReturnStatement => {
                let e = n.expression().map(|e| self.expr(e)).transpose()?;
                let e = match tsrs_ast::get_containing_function(n) {
                    Some(f) if class::is_derived_ctor(f) => Some(self.derived_return(f, e)),
                    Some(f) => match (e, n.expression()) {
                        (Some(e), Some(x)) => Some(self.ret_chk(f, e, x)),
                        (e, _) => e,
                    },
                    _ => e,
                };
                out.push(HStmt::Return(e));
            }
            Kind::ClassDeclaration => {
                let v = self.var_of(self.decl(n));
                let e = self.class(n, Some(v), None)?;
                out.push(HStmt::Expr(e));
            }
            Kind::BreakStatement if n.label().is_none() => out.push(HStmt::Break),
            Kind::ContinueStatement if n.label().is_none() => out.push(HStmt::Continue),
            // hoisted by stmt_list
            Kind::FunctionDeclaration => {}
            Kind::ThrowStatement | Kind::TryStatement => self.exc_stmt(n, out)?,
            _ if self.ns_stmt(n, out)? => {}
            _ if self.flow_stmt(n, out)? => {}
            _ => return self.err(n, "statement"),
        }
        Ok(())
    }

    fn var_list(&mut self, list: P<Node>, out: &mut Vec<HStmt>) -> Res<()> {
        for &d in list.as_variable_declaration_list().declarations.nodes() {
            if pattern::is_pattern(d.name().unwrap()) {
                let Some(init) = d.initializer() else { return self.err(d, "destructuring declaration without initializer") };
                let v = self.expr(init)?;
                self.bind(d, d.name().unwrap(), v, out)?;
                continue;
            }
            let id = self.binding_id(d);
            let v = self.var_of(id);
            let name = d.name().unwrap().text().to_string();
            let init = d.initializer().map(|e| self.expr_named(e, &name)).transpose()?;
            if init.is_none() && vars::is_var_list(list) {
                continue; // `var x;` stores nothing here: the binding keeps what it has (hir_vars.rs `var_cells`)
            }
            out.push(HStmt::Let(v, init));
            self.tdz_mark(id, out);
        }
        Ok(())
    }

    fn ty(&mut self, n: P<Node>) -> HTy {
        // JavaScript (npm packages): no checker types, every value takes the general representation
        if super::npm::is_js(self.file) {
            return HTy::Other;
        }
        let t = self.c.get_type_at_location(n);
        let f = t.flags();
        if f.intersects(TypeFlags::NumberLike) && !f.intersects(TypeFlags::Union) {
            HTy::Num
        } else if f.intersects(TypeFlags::StringLike) && !f.intersects(TypeFlags::Union) {
            HTy::Str
        } else if f.intersects(TypeFlags::BooleanLike) {
            HTy::Bool
        } else if f.intersects(TypeFlags::Void | TypeFlags::Undefined) {
            HTy::Void
        } else if f.intersects(TypeFlags::BigIntLike) && !f.intersects(TypeFlags::Union) {
            HTy::Big
        } else {
            HTy::Other
        }
    }

    /// The variable an identifier refers to (via the checker's symbol → its declaration).
    /// The symbol an identifier reads: for the name of a shorthand property (`{ x }`) the value `x` names, not the property.
    fn value_symbol(&mut self, n: P<Node>) -> Option<P<tsrs_ast::Symbol>> {
        match n.parent() {
            Some(p) if p.kind() == Kind::ShorthandPropertyAssignment && p.name() == Some(n) => self.c.get_shorthand_assignment_value_symbol(Some(p)),
            _ => self.c.get_symbol_at_location_exported(n).and_then(|s| self.js_symbol(n, s)),
        }
    }

    fn resolve(&mut self, n: P<Node>) -> Res<Option<DeclId>> {
        if self.vm_free(n).is_some() {
            return Ok(None); // a name of a node:vm script's context (hir_vm.rs)
        }
        if let Some((s, _)) = self.cts_binding(n) {
            return Ok(Some(self.decl(s)));
        }
        if let Some(id) = self.cjs_resolve(n)? {
            return Ok(Some(id));
        }
        let Some(mut sym) = self.value_symbol(n) else { return Ok(None) };
        if let Some(d) = names::beside_jsdoc_import(sym) {
            return Ok(Some(self.decl(d)));
        }
        if node::is_ambient_global_alias(sym) {
            return Ok(None); // `declare global { export import X = ... }`: no storage here, X is a global
        }
        let imported = sym.flags().intersects(tsrs_ast::SymbolFlags::Alias);
        if let Some(id) = self.node_resolve(n, sym)? {
            return Ok(Some(id));
        }
        if imported {
            // an import binding: the declaration it names in the exporting module (live binding = the same storage)
            sym = self.aliased_symbol(sym);
        }
        let Some(d) = vars::value_decl(sym) else { return Ok(None) };
        if lib::ambient_value_decl(d) {
            return Ok(None); // `declare const / var / let / function / class X`: no storage here, X is a global
        }
        let dfile = tsrs_ast::get_source_file_of_node(d).map(|f| f.file_name().to_string()).unwrap_or_default();
        let id = decl_id(&dfile, d);
        if dfile != self.file.file_name() {
            if self.module_vars.contains(&id) || self.module_funcs.contains(&id) {
                return Ok(Some(id));
            }
            if imported {
                return self.err(n, "this kind of imported binding");
            }
            return Ok(None);
        }
        Ok(Some(id))
    }

    /// The user TypeScript module (or re-exported module) that `e` names as a namespace: an identifier bound to a
    /// namespace (`import * as ns`, `import { X }` where `export * as X` — even merged with a type/interface), or
    /// `ns.sub` where `sub` is itself a namespace export (`export * as sub from "./other.js"`).
    fn ts_ns_of(&mut self, e: P<Node>) -> Res<Option<P<SourceFile>>> {
        match e.kind() {
            Kind::Identifier => {
                if self.cts_binding(e).is_some() || self.is_require_alias(e) || self.is_linked_binding(e) {
                    return Ok(None);
                }
                let Some(sym) = self.c.get_symbol_at_location_exported(e) else { return Ok(None) };
                if !sym.flags().intersects(tsrs_ast::SymbolFlags::Alias) || node::is_ambient_global_alias(sym) {
                    return Ok(None);
                }
                let target = self.aliased_symbol(sym);
                let namespace = target
                    .declarations()
                    .iter()
                    .copied()
                    .find(|d| d.kind() == Kind::SourceFile && !d.as_source_file_p().is_declaration_file())
                    .map(|d| d.as_source_file_p());
                // The checker follows `export default ns` through to the
                // namespace. A static member lookup must still read the
                // snapshot first, including its initialization check.
                if namespace.is_some() && matches!(self.node_binding(e, sym)?,
                    Some(node::NodeBinding::Decl(d, _)) if d.kind() == Kind::ExportAssignment)
                {
                    return Ok(None);
                }
                Ok(namespace)
            }
            Kind::PropertyAccessExpression => {
                let pa = e.as_property_access_expression();
                if pa.question_dot_token().is_some() || pa.name.kind() != Kind::Identifier {
                    return Ok(None);
                }
                let Some(f) = self.ts_ns_of(pa.expression)? else { return Ok(None) };
                Ok(match self.export_of(e, f, pa.name.text())? {
                    Some(node::NodeBinding::Namespace(g)) => Some(g),
                    Some(node::NodeBinding::Decl(d, _)) if d.kind() == Kind::SourceFile && !d.as_source_file_p().is_declaration_file() => Some(d.as_source_file_p()),
                    _ => None,
                })
            }
            Kind::ParenthesizedExpression => self.ts_ns_of(e.expression().unwrap()),
            _ => Ok(None),
        }
    }

    /// `ns.name` where `ns` names a TypeScript module namespace (`ts_ns_of`): the export's storage, or its namespace
    /// object when `name` is itself a `export * as` binding. None when `n` is not that (an ordinary property access).
    fn ns_member(&mut self, n: P<Node>) -> Res<Option<EK>> {
        if n.kind() != Kind::PropertyAccessExpression {
            return Ok(None);
        }
        let pa = n.as_property_access_expression();
        if pa.question_dot_token().is_some() || pa.name.kind() != Kind::Identifier {
            return Ok(None);
        }
        let Some(f) = self.ts_ns_of(pa.expression)? else { return Ok(None) };
        if cts_assignment(f).is_some() { return Ok(None); }
        match self.export_of(n, f, pa.name.text())? {
            Some(node::NodeBinding::Decl(d, _)) if d.kind() == Kind::SourceFile && !d.as_source_file_p().is_declaration_file() => {
                self.module_ns_value(n, d.as_source_file_p()).map(Some)
            }
            Some(node::NodeBinding::Decl(d, _)) if !tsrs_ast::get_source_file_of_node(d).is_some_and(|x| x.is_declaration_file()) => {
                let id = self.node_decl_id(n, d)?;
                Ok(Some(if self.module_funcs.contains(&id) { EK::FuncRef(id) } else { self.module_read(n, id) }))
            }
            Some(node::NodeBinding::Var(id)) => Ok(Some(self.module_read(n, id))),
            Some(node::NodeBinding::Namespace(g)) => self.module_ns_value(n, g).map(Some),
            _ => self.err(pa.name, "this member of a namespace import"),
        }
    }

    fn mk(&mut self, n: P<Node>, k: EK) -> HExpr {
        let ty = self.ty(n);
        HExpr { k, ty }
    }

    fn expr(&mut self, n: P<Node>) -> Res<HExpr> {
        let e = self.expr_untyped(n)?;
        Ok(self.typed(n, e))
    }

    fn expr_untyped(&mut self, n: P<Node>) -> Res<HExpr> {
        if let Some(k) = self.cts_read(n) {
            return Ok(self.mk(n, k));
        }
        if let Some(k) = self.node_expr(n)? {
            return Ok(self.mk(n, k));
        }
        if n.flags().intersects(tsrs_ast::NodeFlags::OptionalChain) || matches!(n.kind(), Kind::VoidExpression | Kind::DeleteExpression) {
            if let Some(k) = self.flow_expr(n)? {
                return Ok(self.mk(n, k));
            }
        }
        if let Some(k) = self.ns_member(n)? {
            return Ok(self.mk(n, k));
        }
        let k = match n.kind() {
            Kind::BigIntLiteral => EK::BigInt(n.text().trim_end_matches('n').to_string()),
            Kind::NumericLiteral => EK::Num(parse_num(n.text()).ok_or_else(|| format!("numeric literal {}", n.text()))?),
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => EK::Str(self.str_lit(n)?),
            Kind::RegularExpressionLiteral => {
                let t = n.text();
                match t.rfind('/').filter(|&e| e > 0 && t.starts_with('/')) {
                    Some(e) => EK::RegExp(t[1..e].to_string(), t[e + 1..].to_string()),
                    None => return self.err(n, "this regular expression literal"),
                }
            }
            Kind::TrueKeyword => EK::Bool(true),
            Kind::FalseKeyword => EK::Bool(false),
            Kind::NullKeyword => EK::Null,
            // type assertions are erased
            Kind::ParenthesizedExpression | Kind::AsExpression | Kind::NonNullExpression | Kind::SatisfiesExpression | Kind::TypeAssertionExpression | Kind::ExpressionWithTypeArguments => {
                return self.expr(n.expression().unwrap());
            }
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression if let Some(k) = self.const_enum_access(n) => k,
            Kind::Identifier => match n.text() {
                "arguments" if let Some(k) = self.arguments_ref(n)? => k,
                // a name of a node:vm script's context (hir_vm.rs); `undefined` stays the constant below
                name if name != "undefined" && let Some(f) = self.vm_free(n) => self.vm_read(n, f),
                _ if let Some((o, k)) = self.ns_ref(n) => EK::Get(Box::new(o), k),
                _ => match self.resolve(n)? {
                    Some(id) if self.module_funcs.contains(&id) => EK::FuncRef(id),
                    Some(id) => self.module_read(n, id),
                    // These globals can be shadowed, including by an import
                    // that is read while evaluating a default export.
                    None if let Some(k) = global_constant(n.text()) => k,
                    // any other free name is read from the global object at run time too (a ReferenceError there when
                    // it is missing; feature probes `typeof X` read it as a property: hir_lib.rs)
                    None if let Some(k) = self.defined(n)? => k, // TSN_DEFINE
                    None => EK::Global(n.text().to_string()),
                },
            },
            Kind::TaggedTemplateExpression => self.tagged_template(n)?,
            Kind::TemplateExpression => {
                let t = n.as_template_expression();
                let mut parts = vec![self.str_lit(t.head)?];
                let mut exprs = Vec::new();
                for &sp in t.template_spans.nodes() {
                    let s = sp.as_template_span();
                    exprs.push(self.expr(s.expression)?);
                    parts.push(self.str_lit(s.literal)?);
                }
                EK::Template(parts, exprs)
            }
            Kind::PrefixUnaryExpression => {
                let u = n.as_prefix_unary_expression();
                match u.operator {
                    Kind::PlusPlusToken | Kind::MinusMinusToken if let Some((rd, place)) = self.free_name_rw(u.operand)? => {
                        EK::Block(vec![HStmt::Expr(rd)], Box::new(HExpr { k: EK::Update { place, inc: u.operator == Kind::PlusPlusToken, prefix: true }, ty: HTy::Other }))
                    }
                    Kind::PlusPlusToken | Kind::MinusMinusToken => EK::Update { place: self.target(u.operand)?, inc: u.operator == Kind::PlusPlusToken, prefix: true },
                    op => {
                        let o = match op {
                            Kind::MinusToken => UnOp::Neg,
                            Kind::PlusToken => UnOp::Plus,
                            Kind::ExclamationToken => UnOp::Not,
                            Kind::TildeToken => UnOp::BitNot,
                            _ => return self.err(n, "prefix operator"),
                        };
                        EK::Unary(o, Box::new(self.expr(u.operand)?))
                    }
                }
            }
            Kind::FunctionExpression | Kind::ArrowFunction => self.func_expr(n)?,
            Kind::ArrayLiteralExpression => self.array_literal(n.as_array_literal_expression().elements.nodes())?,
            Kind::ThisKeyword => self.this_expr(n)?,
            Kind::ClassExpression => return self.class(n, None, None),
            Kind::NewExpression => {
                let ne = n.as_new_expression();
                let callee = self.expr(ne.expression)?;
                let anodes = ne.arguments.map(|l| l.nodes()).unwrap_or(&[]);
                if anodes.iter().any(|a| a.kind() == Kind::SpreadElement) {
                    let k = self.new_spread(n, callee, anodes)?;
                    return Ok(self.mk(n, k));
                }
                let mut args = Vec::new();
                for &a in anodes {
                    args.push(self.expr(a)?);
                }
                let text = callee_text(self.file.text(), ne.expression);
                EK::New(Box::new(callee), args, text)
            }
            Kind::MetaProperty if n.as_meta_property().keyword_token == Kind::NewKeyword => self.new_target_expr(n)?,
            Kind::TypeOfExpression if let Some(g) = self.typeof_free_name(n.expression().unwrap())? => EK::Unary(UnOp::Typeof, Box::new(g)),
            Kind::TypeOfExpression => EK::Unary(UnOp::Typeof, Box::new(self.expr(n.expression().unwrap())?)),
            Kind::PostfixUnaryExpression => {
                let u = n.as_postfix_unary_expression();
                if let Some((rd, place)) = self.free_name_rw(u.operand)? {
                    EK::Block(vec![HStmt::Expr(rd)], Box::new(HExpr { k: EK::Update { place, inc: u.operator == Kind::PlusPlusToken, prefix: false }, ty: HTy::Other }))
                } else {
                    EK::Update { place: self.target(u.operand)?, inc: u.operator == Kind::PlusPlusToken, prefix: false }
                }
            }
            Kind::BinaryExpression => return self.binary(n),
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression if n.expression().is_some_and(|e| e.kind() == Kind::SuperKeyword) => self.super_get(n)?,
            Kind::PropertyAccessExpression if n.as_property_access_expression().name.kind() == Kind::PrivateIdentifier && n.question_dot_token().is_none() => self.priv_get(n)?,
            Kind::ElementAccessExpression if let Some(k) = self.cache_lookup(n)? => k,
            Kind::PropertyAccessExpression if let Some(k) = self.require_prop(n)? => k,
            Kind::PropertyAccessExpression if let Some(k) = self.regexp_legacy(n) => k,
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression if let Some(k) = self.args_access(n)? => k,
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                let (o, k) = self.member(n)?;
                EK::Get(Box::new(o), k)
            }
            Kind::ObjectLiteralExpression => {
                let ps = n.as_object_literal_expression().properties.nodes();
                // computed keys: CreateDataProperty member by member (a [[Set]] would run Object.prototype's setters)
                if ps.iter().any(|&p| matches!(p.kind(), Kind::SpreadAssignment | Kind::GetAccessor | Kind::SetAccessor) || pattern::is_proto_setter(p) || p.name().is_some_and(|n| n.kind() == Kind::ComputedPropertyName)) || class::literal_uses_super(n) {
                    self.object_literal_general(n)?
                } else {
                    let mut props = Vec::new();
                    for &p in ps {
                        props.extend(self.object_member(p)?);
                    }
                    EK::Object(props)
                }
            }
            Kind::ConditionalExpression => {
                let c = n.as_conditional_expression();
                EK::Cond(Box::new(self.expr(c.condition)?), Box::new(self.expr(c.when_true)?), Box::new(self.expr(c.when_false)?))
            }
            Kind::CallExpression if n.as_call_expression().expression.kind() == Kind::SuperKeyword => self.super_call(n, n.as_call_expression().arguments.nodes())?,
            Kind::CallExpression
                if matches!(n.as_call_expression().expression.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression)
                    && n.as_call_expression().expression.expression().is_some_and(|e| e.kind() == Kind::SuperKeyword) =>
            {
                self.super_call_method(n.as_call_expression().expression, n.as_call_expression().arguments.nodes())?
            }
            Kind::CallExpression
                if n.as_call_expression().expression.kind() == Kind::PropertyAccessExpression
                    && n.as_call_expression().expression.as_property_access_expression().name.kind() == Kind::PrivateIdentifier
                    && n.question_dot_token().is_none()
                    && n.as_call_expression().expression.question_dot_token().is_none() =>
            {
                self.priv_call(n.as_call_expression().expression, n.as_call_expression().arguments.nodes())?
            }
            Kind::CallExpression => {
                if let Some(k) = self.cjs_call(n)? {
                    return Ok(self.mk(n, k));
                }
                if let Some(k) = self.require_resolve_call(n)? {
                    return Ok(self.mk(n, k));
                }
                if let Some(k) = self.created_require_call(n)? {
                    return Ok(self.mk(n, k));
                }
                if let Some(k) = self.get_builtin_module_call(n)? {
                    return Ok(self.mk(n, k));
                }
                if let Some(k) = self.builtin_module_table_call(n)? {
                    return Ok(self.mk(n, k));
                }
                if let Some(k) = self.args_apply_call(n)? {
                    let e = self.mk(n, k);
                    return Ok(self.exc_at(n, e));
                }
                let call = n.as_call_expression();
                // `(o.m)()` / `o.m!()` / `(o.m as F)()` keep o as this
                let mut callee = call.expression;
                while matches!(callee.kind(), Kind::ParenthesizedExpression | Kind::NonNullExpression | Kind::AsExpression | Kind::SatisfiesExpression | Kind::TypeAssertionExpression) {
                    callee = callee.expression().unwrap();
                }
                let target = if let Some(t) = self.node_callee(callee)? {
                    t
                } else if let Some(k) = self.ns_member(callee)? {
                    match k {
                        EK::FuncRef(id) => Callee::Func(id),
                        k => Callee::Value(Box::new(self.mk(callee, k))),
                    }
                } else if matches!(callee.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression) {
                    let (o, k) = self.member(callee)?;
                    Callee::Method(Box::new(o), k)
                } else {
                    match callee.kind() {
                        // an exported namespace function variable: called as N.f() (this = N), like TypeScript's emit
                        Kind::Identifier if let Some((o, k)) = self.ns_ref(callee) => Callee::Method(Box::new(o), k),
                        Kind::Identifier => match self.resolve(callee)? {
                            Some(id) if self.module_funcs.contains(&id) => Callee::Func(id),
                            _ => Callee::Value(Box::new(self.expr(callee)?)),
                        },
                        _ => Callee::Value(Box::new(self.expr(callee)?)),
                    }
                };
                if call.question_dot_token().is_some() {
                    return self.err(n, "optional call");
                }
                let e = self.call(n, target, call.arguments.nodes())?;
                return Ok(self.exc_at(n, e));
            }
            Kind::YieldExpression | Kind::AwaitExpression => return self.exc_expr(n),
            _ => return self.err(n, "expression"),
        };
        let e = self.mk(n, k);
        Ok(self.exc_at(n, e))
    }

    /// The cooked value of a string / template literal. The front end keeps a lone surrogate escape (`\\uD800`) as its
    /// 3-byte generalized UTF-8 form (CESU-8 / WTF-8), so the text is lossless; emit_c decodes it to UTF-16 code units.
    fn str_lit(&self, n: P<Node>) -> Res<String> {
        Ok(n.text().to_string())
    }

    /// One plain object-literal member: (key, value) (none for members that are not plain).
    fn object_member(&mut self, p: P<Node>) -> Res<Vec<(Key, HExpr)>> {
        let mut props = Vec::new();
        match p.kind() {
            Kind::PropertyAssignment => {
                let k = self.prop_key(p.name().unwrap())?;
                let v = match &k {
                    Key::Name(nm) => self.expr_named(p.initializer().unwrap(), &nm.clone())?,
                    _ => self.expr(p.initializer().unwrap())?,
                };
                props.push((k, v));
            }
            Kind::ShorthandPropertyAssignment => {
                let name = p.name().unwrap();
                let id = self.c.get_shorthand_assignment_value_symbol(Some(p)).and_then(|s| s.declarations().first().copied());
                let ty = self.ty(name);
                if let Some(h) = id.and_then(ns::ns_holder) {
                    let o = self.ns_obj(h);
                    props.push((Key::Name(name.text().to_string()), HExpr { k: EK::Get(Box::new(o), Key::Name(name.text().to_string())), ty }));
                } else {
                    // the same as the identifier `x` (a function declaration, an import, a global, `undefined`, a captured variable)
                    let v = self.expr(name)?;
                    props.push((Key::Name(name.text().to_string()), v));
                }
            }
            Kind::MethodDeclaration => {
                let k = self.prop_key(p.name().unwrap())?;
                let f = self.func(p, None)?;
                props.push((k, HExpr { k: EK::Func(Box::new(f)), ty: HTy::Other }));
            }
            _ => return self.err(p, "object literal member"),
        }
        Ok(props)
    }

    /// An initializer whose anonymous function / arrow takes the binding's name (NamedEvaluation).
    fn expr_named(&mut self, n: P<Node>, name: &str) -> Res<HExpr> {
        let mut e = n;
        while matches!(e.kind(), Kind::ParenthesizedExpression | Kind::AsExpression | Kind::NonNullExpression | Kind::SatisfiesExpression | Kind::TypeAssertionExpression) {
            e = e.expression().unwrap();
        }
        if matches!(e.kind(), Kind::FunctionExpression | Kind::ArrowFunction) && e.name().is_none() {
            let f = self.func(e, Some(name))?;
            return Ok(HExpr { k: EK::Func(Box::new(f)), ty: HTy::Other });
        }
        if e.kind() == Kind::ClassExpression && e.name().is_none() {
            return self.class(e, None, Some(name));
        }
        self.expr(n)
    }

    fn target(&mut self, n: P<Node>) -> Res<Place> {
        match n.kind() {
            Kind::Identifier => {
                if let Some((o, k)) = self.ns_ref(n) {
                    return Ok(Place::Prop(Box::new(o), k));
                }
                if self.cts_binding(n).is_some() {
                    return self.err(n, "an assignment to an imported binding");
                }
                if let Some(id) = self.resolve(n)? {
                    if self.module_funcs.contains(&id) {
                        return self.err(n, "an assignment to this function declaration");
                    }
                    return Ok(Place::Var(self.var_of(id)));
                }
                if let Some(p) = self.free_name_target(n) {
                    return Ok(p);
                }
            }
            Kind::ParenthesizedExpression | Kind::AsExpression | Kind::NonNullExpression | Kind::SatisfiesExpression | Kind::TypeAssertionExpression => {
                return self.target(n.expression().unwrap());
            }
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression if n.expression().is_some_and(|e| e.kind() == Kind::SuperKeyword) => {
                return self.super_place(n);
            }
            Kind::PropertyAccessExpression if n.as_property_access_expression().name.kind() == Kind::PrivateIdentifier => {
                let pa = n.as_property_access_expression();
                let o = self.expr(pa.expression)?;
                let name = self.priv_name(pa.name)?;
                return Ok(Place::Priv(Box::new(o), Box::new(name)));
            }
            Kind::PropertyAccessExpression | Kind::ElementAccessExpression => {
                let (o, k) = self.member(n)?;
                return Ok(Place::Prop(Box::new(o), k));
            }
            _ => {}
        }
        self.err(n, "assignment target")
    }

    /// `o.name` / `o[expr]`: the object and the key
    fn member(&mut self, n: P<Node>) -> Res<(HExpr, Key)> {
        if n.kind() == Kind::PropertyAccessExpression {
            let pa = n.as_property_access_expression();
            if pa.question_dot_token().is_some() {
                return self.err(n, "optional chaining");
            }
            if pa.name.kind() == Kind::PrivateIdentifier {
                return self.err(n, "private name");
            }
            if pa.name.text() == "cache" && self.is_cjs_require(pa.expression) {
                let k = self.unsupported_cache(n)?;
                return Ok((self.mk(n, k), Key::Name("cache".into())));
            }
            Ok((self.expr(pa.expression)?, Key::Name(pa.name.text().to_string())))
        } else {
            let ea = n.as_element_access_expression();
            if n.question_dot_token().is_some() {
                return self.err(n, "optional chaining");
            }
            let a = ea.argument_expression;
            let key = match a.kind() {
                Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => Key::Name(a.text().to_string()),
                _ => Key::Expr(Box::new(self.expr(a)?)),
            };
            Ok((self.expr(ea.expression)?, key))
        }
    }

    fn prop_key(&mut self, name: P<Node>) -> Res<Key> {
        Ok(match name.kind() {
            Kind::Identifier | Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => Key::Name(name.text().to_string()),
            Kind::NumericLiteral => {
                let v = parse_num(name.text()).ok_or("numeric key")?;
                Key::Name(js_num_key(v))
            }
            Kind::ComputedPropertyName => Key::Expr(Box::new(self.expr(name.expression().unwrap())?)),
            Kind::BigIntLiteral if let Some(k) = pattern::bigint_key(name.text()) => Key::Name(k),
            _ => return self.err(name, "property name"),
        })
    }

    fn binary(&mut self, n: P<Node>) -> Res<HExpr> {
        let b = n.as_binary_expression();
        let op = b.operator_token.kind();
        let right = b.right.get();
        if op == Kind::InKeyword && b.left.kind() == Kind::PrivateIdentifier {
            // `#x in o`
            let name = self.priv_name(b.left)?;
            let o = self.expr(right)?;
            let k = EK::Class(ClassEK::PrivHas { o: Box::new(o), name: Box::new(name) });
            return Ok(self.mk(n, k));
        }
        let simple = |k: Kind| -> Option<BinOp> {
            Some(match k {
                Kind::PlusToken | Kind::PlusEqualsToken => BinOp::Add,
                Kind::MinusToken | Kind::MinusEqualsToken => BinOp::Sub,
                Kind::AsteriskToken | Kind::AsteriskEqualsToken => BinOp::Mul,
                Kind::SlashToken | Kind::SlashEqualsToken => BinOp::Div,
                Kind::PercentToken | Kind::PercentEqualsToken => BinOp::Mod,
                Kind::AsteriskAsteriskToken | Kind::AsteriskAsteriskEqualsToken => BinOp::Exp,
                Kind::LessThanToken => BinOp::Lt,
                Kind::LessThanEqualsToken => BinOp::Le,
                Kind::GreaterThanToken => BinOp::Gt,
                Kind::GreaterThanEqualsToken => BinOp::Ge,
                Kind::EqualsEqualsEqualsToken => BinOp::StrictEq,
                Kind::ExclamationEqualsEqualsToken => BinOp::StrictNe,
                Kind::EqualsEqualsToken => BinOp::LooseEq,
                Kind::ExclamationEqualsToken => BinOp::LooseNe,
                Kind::AmpersandToken | Kind::AmpersandEqualsToken => BinOp::BitAnd,
                Kind::BarToken | Kind::BarEqualsToken => BinOp::BitOr,
                Kind::CaretToken | Kind::CaretEqualsToken => BinOp::BitXor,
                Kind::LessThanLessThanToken | Kind::LessThanLessThanEqualsToken => BinOp::Shl,
                Kind::GreaterThanGreaterThanToken | Kind::GreaterThanGreaterThanEqualsToken => BinOp::Shr,
                Kind::GreaterThanGreaterThanGreaterThanToken | Kind::GreaterThanGreaterThanGreaterThanEqualsToken => BinOp::UShr,
                Kind::InstanceOfKeyword => BinOp::InstanceOf,
                Kind::InKeyword => BinOp::In,
                _ => return None,
            })
        };
        let k = match op {
            Kind::EqualsToken if matches!(strip_paren(b.left).kind(), Kind::ObjectLiteralExpression | Kind::ArrayLiteralExpression) => {
                return self.destructuring_assign(n, strip_paren(b.left), right);
            }
            Kind::EqualsToken if let Some(k) = self.free_name_assign(b.left, right)? => k,
            Kind::EqualsToken => EK::Assign(self.target(b.left)?, None, Box::new(self.expr(right)?)),
            Kind::AmpersandAmpersandToken | Kind::BarBarToken => {
                EK::Logical { and: op == Kind::AmpersandAmpersandToken, a: Box::new(self.expr(b.left)?), b: Box::new(self.expr(right)?) }
            }
            Kind::QuestionQuestionToken => EK::Nullish(Box::new(self.expr(b.left)?), Box::new(self.expr(right)?)),
            Kind::CommaToken => EK::Seq(Box::new(self.expr(b.left)?), Box::new(self.expr(right)?)),
            // `p &&= v` / `p ||= v` / `p ??= v`: the place once, v only when needed (NamedEvaluation for identifiers)
            Kind::AmpersandAmpersandEqualsToken | Kind::BarBarEqualsToken | Kind::QuestionQuestionEqualsToken => {
                let place = self.target(b.left)?;
                let v = match strip_paren(b.left) {
                    l if l.kind() == Kind::Identifier => self.expr_named(right, l.text())?,
                    _ => self.expr(right)?,
                };
                let kind = match op {
                    Kind::AmpersandAmpersandEqualsToken => 0,
                    Kind::BarBarEqualsToken => 1,
                    _ => 2,
                };
                EK::LogicalAssign { place, kind, v: Box::new(v) }
            }
            _ if ast_is_compound(op) => {
                let o = simple(op).ok_or_else(|| format!("operator {op:?}"))?;
                if let Some((rd, place)) = self.free_name_rw(b.left)? {
                    let set = EK::Assign(place, Some(o), Box::new(self.expr(right)?));
                    EK::Block(vec![HStmt::Expr(rd)], Box::new(HExpr { k: set, ty: HTy::Other }))
                } else {
                    let place = self.target(b.left)?;
                    EK::Assign(place, Some(o), Box::new(self.expr(right)?))
                }
            }
            _ => match simple(op) {
                Some(o) => {
                    let (l, r) = (self.expr(b.left)?, self.expr(right)?);
                    match (o, &l.k, &r.k) {
                        // a power of two is exact: no pow at run time (`2 ** 32`, the usual way to write such a constant)
                        (BinOp::Exp, EK::Num(x), EK::Num(y)) if *x == 2.0 && y.fract() == 0.0 && (0.0..1024.0).contains(y) => EK::Num(2f64.powi(*y as i32)),
                        _ => EK::Bin(o, Box::new(l), Box::new(r)),
                    }
                }
                None => return self.err(n, "binary operator"),
            },
        };
        let e = self.mk(n, k);
        // a property store: V8 reports it at the end of the target (`o.p| = v`)
        Ok(match exc::member_end(b.left) {
            Some(off) if matches!(&e.k, EK::Assign(Place::Prop(..), ..)) => self.at_end(off, e),
            _ if AUDIT_LOCS.load(std::sync::atomic::Ordering::Relaxed) => self.at_off(n, e),
            _ => e,
        })
    }
}

/// The source text of a node (without leading trivia).
pub fn node_text(text: &str, n: P<Node>) -> String {
    let end = (n.end().source_offset().unwrap_or(0) as usize).min(text.len());
    let start = crate::diag::skip_trivia(text, n.pos().source_offset().unwrap_or(0) as usize).min(end);
    text.get(start..end).unwrap_or("").to_string()
}

/// The source text of a callee (for "x is not a constructor" / "x is not a function" messages, as Node prints them).
pub fn callee_text(text: &str, mut n: P<Node>) -> String {
    // V8 prints the callee without parentheses (and Node strips the types)
    while matches!(n.kind(), Kind::ParenthesizedExpression | Kind::AsExpression | Kind::NonNullExpression | Kind::SatisfiesExpression | Kind::TypeAssertionExpression) {
        n = n.expression().unwrap();
    }
    let start = crate::diag::skip_trivia(text, n.pos().source_offset().unwrap_or(0) as usize).min(text.len());
    let end = (n.end().source_offset().unwrap_or(0) as usize).min(text.len()).max(start);
    text[start..end].to_string()
}

/// Instance keys a constructor function assigns as `this.k = …` (distinct names): the inline-capacity hint.
fn this_keys(f: P<Node>) -> Vec<String> {
    fn walk(n: P<Node>, keys: &mut Vec<String>) {
        if n.kind() == Kind::BinaryExpression && n.as_binary_expression().operator_token.kind() == Kind::EqualsToken {
            let l = n.as_binary_expression().left;
            if l.kind() == Kind::PropertyAccessExpression && l.as_property_access_expression().expression.kind() == Kind::ThisKeyword {
                let k = l.as_property_access_expression().name.text().to_string();
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        if is_fn(n.kind()) && n.kind() != Kind::ArrowFunction {
            return;
        }
        n.for_each_child(&mut |c| {
            walk(c, keys);
            false
        });
    }
    let mut keys = Vec::new();
    if let Some(b) = f.body() {
        walk(b, &mut keys);
    }
    keys
}

fn strip_paren(mut e: P<Node>) -> P<Node> {
    while e.kind() == Kind::ParenthesizedExpression {
        e = e.expression().unwrap();
    }
    e
}

fn ast_is_compound(k: Kind) -> bool {
    tsrs_ast::is_assignment_operator(k) && k != Kind::EqualsToken
}

/// JS numeric literal text → value (decimal, hex, octal, binary; `_` separators).
pub fn parse_num(t: &str) -> Option<f64> {
    let t = t.replace('_', "");
    let radix = |s: &str, r: u32| u128::from_str_radix(s, r).ok().map(|v| v as f64);
    match t.get(..2) {
        Some("0x") | Some("0X") => radix(&t[2..], 16),
        Some("0o") | Some("0O") => radix(&t[2..], 8),
        Some("0b") | Some("0B") => radix(&t[2..], 2),
        _ => t.parse().ok(),
    }
}

pub fn line_col(text: &str, pos: usize) -> (usize, usize) {
    let pos = crate::diag::skip_trivia(text, pos).min(text.len());
    let before = &text[..pos];
    let line = before.matches('\n').count() + 1;
    let col = before.len() - before.rfind('\n').map(|i| i + 1).unwrap_or(0) + 1;
    (line, col)
}

/// The property key string of a numeric literal key (ToString of the number).
pub fn js_num_key(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e21 { format!("{}", v as i64) } else { format!("{v}") }
}
