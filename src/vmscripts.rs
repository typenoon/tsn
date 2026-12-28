//! node:vm code known at compile time (lib/node/vm.ts). A tsn program has no JavaScript engine, but the code a program
//! hands to node:vm is often a string literal: `vm.runInContext("…", ctx)`, `new vm.Script("…")`. Each such text is
//! compiled with the program, as the body of a function of the context's global object, in a generated module that
//! registers it under its exact text (lib/node/internal/vm_scripts.ts) and runs before the program. node:vm finds a script
//! by its text at run time. Of any other text, only `this` or one identifier runs (lib/node/internal/vm_scripts.ts
//! `simple`); the rest stays a run-time refusal (ERR_TSN_UNSUPPORTED).
//!
//! 1. The literals are the first arguments of calls whose callee is node:vm's (vm_callee.rs).
//! 2. A text is checked as the script it is, before anything is rewritten (`valid`): one that Node would answer with a
//!    SyntaxError is not compiled.
//! 3. The script is rewritten as a function body (`script`); hir_vm.rs lowers the names and `this`:
//!    - a name that no declaration of the script gives is a property of the context, else a built-in;
//!    - a top-level `var` is such a name too: `__tsn_free` declares it first (without touching the context object), its
//!      initializer is an assignment (`var a = 1, b` → `void (a = 1, 0)`); so is a top-level function declaration, assigned
//!      when the script starts;
//!    - the completion value is the one V8 computes (vm_completion.rs).
//!
//! A script that uses what this cannot express is not compiled, so running it is refused: `eval`, `with`, `arguments` /
//! `return` / `new.target` / `super` outside functions, `import`, sloppy-only syntax, a sloppy function declaration inside a
//! block (it is also a variable outside that block), `arguments` that alias parameters, a read of a `let` above its
//! declaration. Known differences (docs/known-differences.md): top-level `let` /
//! `const` / `class` stay the script's own, a later script of the same context does not see them.
use crate::vm_completion::{self as completion, Store, VALUE};
use rustc_hash::FxHashSet;
use std::sync::{Arc, OnceLock};
use tsrs_ast::{FunctionFlags, Kind, Node, NodeFlags, SourceFile};
use tsrs_core::{CompilerOptions, P, ScriptTarget, Tristate};
use tsrs_vfs::FS;

/// The specifier the generated module imports the registry by (nodelib.rs maps it to lib/node/internal/vm_scripts.ts).
use crate::nodelib::VM_SCRIPTS_SPEC as SPEC;
/// The name of the generated module's file, in the project's directory (no such file exists there: decorators.rs's way).
pub const FILE_NAME: &str = ".tsn-vm-scripts.mjs";

/// The variables of a compiled script that hold its top-level functions (a script that names `__tsn_…` is not compiled).
pub const FN_PREFIX: &str = "__tsn_fn";

/// Reserved words of strict code only: a sloppy script may name a variable so, the generated (strict) module may not.
const STRICT_RESERVED: &[&str] = &["implements", "interface", "let", "package", "private", "protected", "public", "static", "yield"];

/// The ECMAScript globals of a new V8 context that tsn has (lib/node/vm.ts installs them on a DONT_CONTEXTIFY global):
/// a script's free name that the context object does not have reads the program's built-in of that name (hir_vm.rs).
/// Sorted. lib/node/internal/vm_scripts.ts has the same names for code known only at run time, but for Intl, Atomics and
/// WebAssembly: a script that names one of these brings its module into the program (`globals`), run-time code cannot.
/// (What a V8 context has and tsn does not is `lacking` there.)
pub const BUILTINS: &[&str] = &[
    "AggregateError", "Array", "ArrayBuffer", "Atomics", "BigInt", "BigInt64Array", "BigUint64Array", "Boolean", "DataView", "Date", "Error",
    "EvalError", "FinalizationRegistry", "Float32Array", "Float64Array", "Function", "Infinity", "Int16Array", "Int32Array",
    "Int8Array", "Intl", "Iterator", "JSON", "Map", "Math", "NaN", "Number", "Object", "Promise", "Proxy", "RangeError",
    "ReferenceError", "Reflect", "RegExp", "Set", "SharedArrayBuffer", "String", "Symbol", "SyntaxError", "TypeError", "URIError", "Uint16Array",
    "Uint32Array", "Uint8Array", "Uint8ClampedArray", "WeakMap", "WeakRef", "WeakSet", "WebAssembly", "decodeURI", "decodeURIComponent",
    "encodeURI", "encodeURIComponent", "escape", "isFinite", "isNaN", "parseFloat", "parseInt", "undefined", "unescape",
];

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.binary_search(&name).is_ok()
}

/// The other globals of Node's main context (24.22.2). tsn installs one only in a program that uses it, so a script that
/// finds one missing there is refused: in Node it is not. Sorted.
const NODE_GLOBALS: &[&str] = &[
    "AbortController", "AbortSignal", "Blob", "BroadcastChannel", "Buffer", "ByteLengthQueuingStrategy", "CloseEvent", "CompressionStream",
    "CountQueuingStrategy", "Crypto", "CryptoKey", "CustomEvent", "DOMException", "DecompressionStream", "Event", "EventTarget", "File", "FormData",
    "Headers", "MessageChannel", "MessageEvent", "MessagePort", "Navigator", "Performance", "PerformanceEntry", "PerformanceMark", "PerformanceMeasure",
    "PerformanceObserver", "PerformanceObserverEntryList", "PerformanceResourceTiming", "ReadableByteStreamController", "ReadableStream",
    "ReadableStreamBYOBReader", "ReadableStreamBYOBRequest", "ReadableStreamDefaultController", "ReadableStreamDefaultReader", "Request", "Response",
    "SubtleCrypto", "TextDecoder", "TextDecoderStream", "TextEncoder", "TextEncoderStream", "TransformStream", "TransformStreamDefaultController",
    "URL", "URLPattern", "URLSearchParams", "WebSocket", "WritableStream", "WritableStreamDefaultController", "WritableStreamDefaultWriter", "atob",
    "btoa", "clearImmediate", "clearInterval", "clearTimeout", "crypto", "fetch", "global", "navigator", "performance", "process", "queueMicrotask",
    "setImmediate", "setInterval", "setTimeout", "structuredClone",
];

/// The second argument of `__tsn_free` (lib/node/internal/vm_scripts.ts `free`): what the script does with the name.
pub const READ: u32 = 0;
pub const TYPEOF: u32 = 1;
pub const STORE: u32 = 2;
const DECLARE: u32 = 3;
pub const MEMBER: u32 = 4;

pub fn how(name: &str, how: u32) -> u32 {
    how + if NODE_GLOBALS.binary_search(&name).is_ok() { 8 } else { 0 }
}

/// Node's global object has a property `name`: in a script, `globalThis.name` of a context without one is not undefined.
pub fn is_global(name: &str) -> bool {
    is_builtin(name) || NODE_GLOBALS.binary_search(&name).is_ok() || matches!(name, "console" | "eval" | "Float16Array" | "SuppressedError" | "DisposableStack" | "AsyncDisposableStack")
}

/// The text of a script, and whether it may run in the program's own context (runInThisContext).
pub type Code = (String, bool);

/// The generated module's path, and the texts of its scripts that may run in the program's own context.
static FILE: OnceLock<(String, FxHashSet<String>)> = OnceLock::new();

/// The generated module's path, once `generate` made one.
pub fn file() -> Option<&'static str> {
    FILE.get().map(|f| f.0.as_str())
}

pub fn is_script_file(name: &str) -> bool {
    file() == Some(name)
}

/// The globals of built-in modules (nodelib::GLOBALS) that the scripts of the generated module `file` read, so their
/// modules must run before the program. In another context these are only the built-ins a script falls back to (Atomics,
/// WebAssembly); a script that may run in the program's own context reads any of them (URL, Buffer, process).
pub fn globals(c: &mut tsrs_checker::Checker, file: P<SourceFile>) -> Vec<&'static str> {
    let mut used = Vec::new();
    for s in file.as_node().statements() {
        if s.kind() != Kind::ExpressionStatement {
            continue; // the import of the registry
        }
        let Some(call) = s.expression().filter(|x| x.kind() == Kind::CallExpression) else { continue };
        let &[code, run] = call.as_call_expression().arguments.nodes() else { continue };
        let own = FILE.get().is_some_and(|f| f.1.contains(code.text()));
        used.extend(crate::nodelib::globals_used(c, [run]).into_iter().filter(|g| own || is_builtin(g)));
    }
    used
}

fn walk(n: P<Node>, f: &mut dyn FnMut(P<Node>)) {
    f(n);
    n.for_each_child(&mut |c| {
        walk(c, f);
        false
    });
}

/// The string literals the files pass as node:vm code (sorted, each text once).
pub fn literals(files: &[P<SourceFile>]) -> Vec<Code> {
    let mut out = std::collections::BTreeMap::new();
    for &sf in files {
        // (a file that reaches node:vm names it)
        if crate::nodelib::is_lib_file(sf) || !["\"vm\"", "'vm'", "`vm`", "node:vm"].iter().any(|c| sf.text().contains(c)) {
            continue;
        }
        tsrs_binder::bind_source_file(sf);
        walk(sf.as_node(), &mut |n| {
            if let Some((a, own)) = crate::vm_callee::code_literal(sf, n) {
                *out.entry(a.text().to_string()).or_insert(false) |= own;
            }
        });
    }
    out.into_iter().collect()
}

pub fn parse(name: &str, text: &str) -> P<SourceFile> {
    let opts = tsrs_ast::SourceFileParseOptions {
        file_name: name.to_string(),
        path: tsrs_core::tspath::Path::new(name.to_string()),
        external_module_indicator_options: Default::default(),
    };
    tsrs_parser::parse_source_file(opts, text, tsrs_core::ScriptKind::JS)
}

fn start(text: &str, n: P<Node>) -> usize {
    crate::diag::skip_trivia(text, n.pos().source_offset().unwrap_or(0) as usize)
}

fn end(n: P<Node>) -> usize {
    n.end().source_offset().unwrap_or(0) as usize
}

/// `arguments`, `new.target` and `super` belong to these (an arrow function uses its outer one's)
fn own_this(k: Kind) -> bool {
    matches!(
        k,
        Kind::FunctionDeclaration
            | Kind::FunctionExpression
            | Kind::MethodDeclaration
            | Kind::Constructor
            | Kind::GetAccessor
            | Kind::SetAccessor
            | Kind::ClassStaticBlockDeclaration
            | Kind::PropertyDeclaration
    )
}

fn is_fn(k: Kind) -> bool {
    own_this(k) || k == Kind::ArrowFunction
}

/// n is the name of a property (`o.x`, `{ x: 1 }`, a method, a class field, `{ x: y } = o`), not a binding's
fn is_property_name(n: P<Node>) -> bool {
    n.parent().is_some_and(|p| match p.kind() {
        Kind::PropertyAccessExpression | Kind::PropertyAssignment | Kind::MethodDeclaration | Kind::PropertyDeclaration | Kind::GetAccessor | Kind::SetAccessor => p.name() == Some(n),
        Kind::BindingElement => p.property_name() == Some(n),
        _ => false,
    })
}

fn bound_names(n: P<Node>, out: &mut Vec<String>) {
    match n.kind() {
        Kind::Identifier => out.push(n.text().to_string()),
        Kind::VariableDeclaration | Kind::BindingElement => {
            if let Some(x) = n.name() {
                bound_names(x, out);
            }
        }
        Kind::ObjectBindingPattern | Kind::ArrayBindingPattern => {
            n.for_each_child(&mut |c| {
                bound_names(c, out);
                false
            });
        }
        _ => {}
    }
}

/// The function around n (its parameters are outside it for `await` and `yield`) has the flag
fn within(n: P<Node>, flag: FunctionFlags) -> bool {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if is_fn(p.kind()) || p.kind() == Kind::ClassStaticBlockDeclaration {
            return p.body() == Some(cur) && tsrs_ast::get_function_flags(Some(p)).intersects(flag);
        }
        cur = p;
    }
    false
}

/// The names `var` declares in n, outside its functions
fn var_names(n: P<Node>, out: &mut Vec<String>) {
    if n.kind() == Kind::VariableDeclarationList && !n.flags().intersects(NodeFlags::BlockScoped) {
        n.as_variable_declaration_list().declarations.nodes().iter().for_each(|d| bound_names(*d, out));
    }
    if !is_fn(n.kind()) {
        n.for_each_child(&mut |c| {
            var_names(c, out);
            false
        });
    }
}

/// A `let`, `const`, `class` or (`!body`: in a block, not a function's body or the script) function of these statements has
/// the name of a `var` in them, at any depth, or in strict code (the one where a block's functions are compiled) of each
/// other: SyntaxErrors that TypeScript reports for `let` and `const` only.
fn redeclares(statements: &[P<Node>], body: bool) -> bool {
    let mut names = Vec::new();
    for s in statements {
        match s.kind() {
            Kind::VariableStatement => {
                let l = s.as_variable_statement().declaration_list;
                if l.flags().intersects(NodeFlags::BlockScoped) {
                    l.as_variable_declaration_list().declarations.nodes().iter().for_each(|d| bound_names(*d, &mut names));
                }
            }
            Kind::ClassDeclaration => names.extend(s.name().map(|x| x.text().to_string())),
            Kind::FunctionDeclaration if !body => names.extend(s.name().map(|x| x.text().to_string())),
            _ => {}
        }
    }
    let mut seen = FxHashSet::default();
    if !names.iter().all(|n| seen.insert(n.as_str())) {
        return true;
    }
    let mut vars = Vec::new();
    if !names.is_empty() {
        statements.iter().for_each(|s| var_names(*s, &mut vars));
    }
    names.iter().any(|n| vars.contains(n))
}

/// `for (n in …)` / `for (n of …)` can assign to n (`for (i = 0 in {})` is a SyntaxError)
fn is_for_target(n: P<Node>) -> bool {
    match n.kind() {
        Kind::ParenthesizedExpression => n.expression().is_some_and(|x| !matches!(x.kind(), Kind::ArrayLiteralExpression | Kind::ObjectLiteralExpression) && is_for_target(x)),
        k => matches!(k, Kind::VariableDeclarationList | Kind::Identifier | Kind::PropertyAccessExpression | Kind::ElementAccessExpression | Kind::ArrayLiteralExpression | Kind::ObjectLiteralExpression),
    }
}

/// `arguments` here is in a class's field initializer or static block, which have none
fn in_class_initializer(n: P<Node>) -> bool {
    let mut cur = n.parent();
    while let Some(p) = cur {
        if own_this(p.kind()) {
            return matches!(p.kind(), Kind::PropertyDeclaration | Kind::ClassStaticBlockDeclaration);
        }
        cur = p.parent();
    }
    false
}

/// Sloppy function f may see that `arguments` and its parameters are the same variables, which tsn's `arguments` (strict
/// code's) are not: it stores to a parameter or to `arguments`, or lets `arguments` go anywhere but `arguments.length`,
/// `arguments[i]`, `...arguments` and an argument of `.apply` / `.call`; or it uses `arguments.callee`.
fn aliases_arguments(f: P<Node>, body: P<Node>) -> bool {
    let mut uses = Vec::new();
    fn own(n: P<Node>, uses: &mut Vec<P<Node>>) {
        if n.kind() == Kind::Identifier && n.text() == "arguments" && !is_property_name(n) {
            uses.push(n);
        }
        if !own_this(n.kind()) {
            n.for_each_child(&mut |c| {
                own(c, uses);
                false
            });
        }
    }
    own(body, &mut uses);
    if uses.is_empty() {
        return false;
    }
    let stored = |n: P<Node>| tsrs_ast::is_assignment_target(n);
    let plain = |u: P<Node>| {
        let p = u.parent().unwrap();
        match p.kind() {
            Kind::PropertyAccessExpression => p.name().is_some_and(|x| x.text() == "length") && !stored(p),
            Kind::ElementAccessExpression => p.as_element_access_expression().expression == u && !stored(p) && p.parent().is_none_or(|d| d.kind() != Kind::DeleteExpression),
            Kind::SpreadElement => true,
            Kind::CallExpression => {
                let c = p.as_call_expression().expression;
                c.kind() == Kind::PropertyAccessExpression && matches!(c.name().unwrap().text(), "apply" | "call") && {
                    // `f.apply(this, arguments)` and `slice.call(arguments, 1)` read it; `shift.call(arguments)` does not only
                    let m = c.expression().unwrap();
                    c.name().unwrap().text() == "apply" || (m.kind() == Kind::PropertyAccessExpression && matches!(m.name().unwrap().text(), "slice" | "map" | "forEach" | "filter" | "join" | "concat" | "indexOf"))
                }
            }
            _ => false,
        }
    };
    let mut names = Vec::new();
    for &p in f.parameters() {
        if let Some(x) = p.name() {
            bound_names(x, &mut names);
        }
    }
    let callee = |u: P<Node>| u.parent().is_some_and(|p| p.kind() == Kind::PropertyAccessExpression && p.name().is_some_and(|x| x.text() == "callee"));
    if names.is_empty() {
        return uses.into_iter().any(callee);
    }
    let mut stores = false;
    walk(body, &mut |n| stores |= n.kind() == Kind::Identifier && names.iter().any(|x| x == n.text()) && !is_property_name(n) && (stored(n) || n.parent().is_some_and(|p| matches!(p.kind(), Kind::VariableDeclaration | Kind::FunctionDeclaration) && p.name() == Some(n))));
    stores || !uses.into_iter().all(plain)
}

/// A block of statements starts with "use strict"
fn strict_prologue(statements: &[P<Node>]) -> bool {
    statements
        .iter()
        .map_while(|s| (s.kind() == Kind::ExpressionStatement).then(|| s.expression()).flatten().filter(|x| x.kind() == Kind::StringLiteral))
        .any(|x| x.text() == "use strict")
}

/// A change of the script's text. At one offset, what closes comes before what opens, and what opens goes from the outside in.
struct Edit {
    at: usize,
    order: (u8, std::cmp::Reverse<usize>),
    removed: usize,
    text: String,
}

#[derive(Default)]
struct Rewrite {
    edits: Vec<Edit>,
    vars: Vec<String>,
    funcs: Vec<String>,
    refused: bool,
}

/// Where a node is: in the script's own code as `arguments` and `new.target` see it (`own`), as `var` does (`var`: arrow
/// functions count), and whether it is strict code.
#[derive(Clone, Copy)]
struct At {
    own: bool,
    var: bool,
    strict: bool,
}

impl Rewrite {
    /// `open` before the text from..to, `close` after it
    fn wrap(&mut self, from: usize, to: usize, open: String, close: &str) {
        self.edits.push(Edit { at: from, order: (1, std::cmp::Reverse(to)), removed: 0, text: open });
        self.edits.push(Edit { at: to, order: (0, std::cmp::Reverse(from)), removed: 0, text: close.into() });
    }

    fn replace(&mut self, from: usize, to: usize, text: &str) {
        self.edits.push(Edit { at: from, order: (2, std::cmp::Reverse(to)), removed: to - from, text: text.into() });
    }

    fn visit(&mut self, text: &str, n: P<Node>, at: At) {
        if self.refused {
            return;
        }
        let k = n.kind();
        let mut inner = At { own: at.own && !own_this(k), var: at.var && !is_fn(k), strict: at.strict };
        match k {
            Kind::Identifier if !is_property_name(n) => {
                let t = n.text();
                if t == "eval" || t.starts_with("__tsn_") || (t == "arguments" && (at.own || in_class_initializer(n))) || STRICT_RESERVED.contains(&t) {
                    self.refused = true;
                }
            }
            // sloppy-only syntax (the generated module is strict code): legacy octal numbers and escapes, `delete name`
            Kind::NumericLiteral => {
                let raw = &text[start(text, n)..end(n)];
                if raw.len() > 1 && raw.starts_with('0') && raw.as_bytes()[1].is_ascii_digit() {
                    self.refused = true;
                }
            }
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail => {
                let raw = text[start(text, n)..end(n)].as_bytes();
                let mut i = 0;
                while i + 1 < raw.len() {
                    if raw[i] == b'\\' {
                        let c = raw[i + 1];
                        if (b'1'..=b'9').contains(&c) || (c == b'0' && raw.get(i + 2).is_some_and(|d| d.is_ascii_digit())) {
                            self.refused = true;
                        }
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            Kind::DeleteExpression if n.expression().is_some_and(|x| x.kind() == Kind::Identifier) => self.refused = true,
            Kind::WithStatement => self.refused = true,
            // SyntaxErrors in Node that TypeScript's parser takes in a JavaScript file (a decorator reaching code generation
            // would fail the program's build: compile.rs)
            Kind::Decorator | Kind::JsxElement | Kind::JsxSelfClosingElement | Kind::JsxFragment => self.refused = true,
            Kind::ReturnStatement if at.var => self.refused = true,
            // (a SyntaxError in a script, which the parser takes as a module's)
            Kind::AwaitExpression if !within(n, FunctionFlags::Async) => self.refused = true,
            Kind::ForInStatement | Kind::ForOfStatement if !is_for_target(n.as_for_in_or_of_statement().initializer) => self.refused = true,
            Kind::ForOfStatement if n.as_for_in_or_of_statement().await_modifier.is_some() && !within(n, FunctionFlags::Async) => self.refused = true,
            Kind::YieldExpression if !within(n, FunctionFlags::Generator) => self.refused = true,
            Kind::MetaProperty | Kind::SuperKeyword if at.own => self.refused = true,
            Kind::CallExpression if n.as_call_expression().expression.kind() == Kind::ImportKeyword => self.refused = true,
            Kind::FunctionDeclaration => {
                let p = n.parent().unwrap();
                let body = p.kind() == Kind::Block && p.parent().is_some_and(|f| is_fn(f.kind()));
                if p.kind() == Kind::SourceFile {
                    match n.name() {
                        Some(x) => self.funcs.push(x.text().to_string()),
                        None => self.refused = true,
                    }
                } else if !body && (!at.strict || !matches!(p.kind(), Kind::Block | Kind::CaseClause | Kind::DefaultClause)) {
                    self.refused = true; // (Annex B.3.2: also a variable of the function or script around the block)
                }
            }
            Kind::VariableDeclarationList if at.var && !n.flags().intersects(NodeFlags::BlockScoped) => self.var_list(text, n),
            Kind::ClassDeclaration | Kind::ClassExpression => inner.strict = true,
            // SyntaxErrors in Node that TypeScript does not report in JavaScript
            Kind::Parameter if n.name().is_some_and(|x| x.kind() == Kind::Identifier && x.text() == "this") => self.refused = true,
            Kind::ObjectLiteralExpression => {
                let proto = |p: &&P<Node>| p.kind() == Kind::PropertyAssignment && p.name().is_some_and(|x| matches!(x.kind(), Kind::Identifier | Kind::StringLiteral) && x.text() == "__proto__");
                self.refused |= n.as_object_literal_expression().properties.nodes().iter().filter(proto).count() > 1;
            }
            Kind::Block => self.refused |= redeclares(n.statements(), n.parent().is_some_and(|p| is_fn(p.kind()))),
            Kind::CaseBlock => {
                let all: Vec<P<Node>> = n.as_case_block().clauses.nodes().iter().flat_map(|c| c.as_case_or_default_clause().statements.nodes().iter().copied()).collect();
                self.refused |= redeclares(&all, false);
            }
            Kind::PrivateIdentifier => {
                let mut cur = n.parent();
                while let Some(p) = cur
                    && !(matches!(p.kind(), Kind::ClassDeclaration | Kind::ClassExpression) && p.members().iter().any(|m| m.name().is_some_and(|x| x.kind() == Kind::PrivateIdentifier && x.text() == n.text())))
                {
                    cur = p.parent();
                }
                self.refused |= cur.is_none();
            }
            Kind::CatchClause => {
                // (`catch (e) { var e }` is allowed, `catch ([e]) { var e }` is not)
                let (mut bound, mut vars) = (Vec::new(), Vec::new());
                if let Some(x) = n.as_catch_clause().variable_declaration.and_then(|d| d.name()).filter(|x| x.kind() != Kind::Identifier) {
                    bound_names(x, &mut bound);
                    var_names(n.as_catch_clause().block, &mut vars);
                }
                self.refused |= bound.iter().any(|b| vars.contains(b));
            }
            _ => {}
        }
        if is_fn(k) && n.body().is_some_and(|b| b.kind() == Kind::Block && strict_prologue(b.statements())) {
            inner.strict = true;
        }
        // (`class A<> {}`, `f<>()`: the parser reports only lists with something in them)
        let types = match k {
            Kind::CallExpression | Kind::NewExpression | Kind::TaggedTemplateExpression | Kind::ExpressionWithTypeArguments => n.type_argument_list(),
            Kind::ClassDeclaration | Kind::ClassExpression => n.type_parameter_list(),
            _ if is_fn(k) && !matches!(k, Kind::ClassStaticBlockDeclaration | Kind::PropertyDeclaration) => n.type_parameter_list(),
            _ => None,
        };
        self.refused |= types.is_some_and(|l| l.nodes().is_empty());
        if own_this(k) && !inner.strict && n.body().is_some_and(|b| aliases_arguments(n, b)) {
            self.refused = true;
        }
        n.for_each_child(&mut |c| {
            self.visit(text, c, inner);
            false
        });
    }

    /// `var a = 1, b, {c} = o` → `void (a = 1, 0, {c} = o)` (`void`: a statement of its own whatever follows; a variable without
    /// a value is not read), `for (var x in o)` → `for (x in o)`
    fn var_list(&mut self, text: &str, n: P<Node>) {
        let decls = n.as_variable_declaration_list().declarations.nodes();
        for &d in decls {
            bound_names(d, &mut self.vars);
        }
        let at = start(text, n);
        let parent = n.parent().unwrap();
        if !text[at..].starts_with("var") || decls.is_empty() {
            self.refused = true;
        } else if matches!(parent.kind(), Kind::ForInStatement | Kind::ForOfStatement) {
            self.refused |= decls.iter().any(|d| d.initializer().is_some());
            self.replace(at, at + 3, "");
        } else {
            self.replace(at, at + 3, "void (");
            for d in decls.iter().filter(|d| d.initializer().is_none()) {
                self.replace(start(text, *d), end(*d), "0");
            }
            let close = if parent.kind() == Kind::VariableStatement && !text[..end(parent)].ends_with(';') { ");" } else { ")" };
            self.edits.push(Edit { at: end(n), order: (0, std::cmp::Reverse(at)), removed: 0, text: close.into() });
        }
    }

    fn completion(&mut self, text: &str, statements: &[P<Node>]) {
        for s in completion::stores(statements) {
            match s {
                Store::Expression(n) => {
                    let e = n.expression().unwrap();
                    let mut x = e;
                    while x.kind() == Kind::ParenthesizedExpression {
                        x = x.expression().unwrap();
                    }
                    // (an assignment would name an anonymous function after the variable)
                    let zero = if matches!(x.kind(), Kind::FunctionExpression | Kind::ClassExpression | Kind::ArrowFunction) { "0, " } else { "" };
                    self.wrap(start(text, e), end(e), format!("{VALUE} = ({zero}"), if text[..end(n)].ends_with(';') { ")" } else { ");" });
                }
                Store::UndefinedBefore(n) => self.wrap(start(text, n), end(n), format!("{{{VALUE} = void 0;"), "}"),
                Store::UndefinedIn(b) => self.wrap(start(text, b) + 1, end(b) - 1, format!("{VALUE} = void 0;"), ""),
                Store::Keep(b) => {
                    let (save, restore) = completion::keep();
                    self.wrap(start(text, b) + 1, end(b) - 1, save, &restore);
                }
            }
        }
    }

    /// The script from offset `from`, with the edits
    fn apply(mut self, code: &str, from: usize) -> Option<String> {
        self.edits.sort_by_key(|e| (e.at, e.order));
        let mut body = String::new();
        let mut at = from;
        for e in &self.edits {
            if e.at < at {
                return None; // overlapping edits: not expected
            }
            body.push_str(&code[at..e.at]);
            body.push_str(&e.text);
            at = e.at + e.removed;
        }
        body.push_str(&code[at..]);
        Some(body)
    }
}

/// A JavaScript string literal of `s`.
fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// TypeScript's errors that are SyntaxErrors in Node, beyond those it reports for plain JavaScript itself: assignments to
/// what is no place, `super` and constructors, "use strict" under complex parameters, a line break after `throw`, …
/// And 2448 / 2449, a read of a `let` / `const` / `class` above its declaration: Node throws a ReferenceError there, tsn
/// does not (hir_tdz.rs).
const EARLY_ERRORS: &[i32] = &[1142, 1198, 1346, 1347, 2335, 2337, 2357, 2364, 2392, 2406, 2448, 2449, 2451, 2481, 2487, 2660, 2699, 2777, 2779, 2780, 2781, 18011];
/// ... and those about regular expressions
const REGEXP_ERRORS: std::ops::RangeInclusive<i32> = 1499..=1539;

/// "Duplicate identifier"
const DUPLICATE: i32 = 2300;

/// A declaration reported as a duplicate (the name at offset `at`) is a `var` or a function of a whole script or function
/// body, which may share their name with each other (TypeScript reports a `var` beside a function).
fn may_share_name(file: P<SourceFile>, at: usize) -> bool {
    let mut ok = false;
    walk(file.as_node(), &mut |n| {
        if n.kind() == Kind::Identifier && start(file.text(), n) == at && let Some(p) = n.parent() {
            ok |= match p.kind() {
                Kind::VariableDeclaration | Kind::BindingElement => {
                    let mut list = p;
                    while matches!(list.kind(), Kind::VariableDeclaration | Kind::BindingElement | Kind::ObjectBindingPattern | Kind::ArrayBindingPattern) {
                        list = list.parent().unwrap();
                    }
                    list.kind() == Kind::VariableDeclarationList && !list.flags().intersects(NodeFlags::BlockScoped)
                }
                Kind::FunctionDeclaration => p.parent().is_some_and(|b| b.kind() == Kind::SourceFile || b.parent().is_some_and(|f| is_fn(f.kind()))),
                _ => false,
            };
        }
    });
    ok
}

/// Whether each text is a script Node compiles: no error of the parser, and no early error (a name declared twice, a `break`
/// outside a loop, an undeclared private name, …), found on the text itself.
fn valid(base: &Arc<dyn FS>, codes: &[Code]) -> Vec<bool> {
    const PATH: &str = "/tsn-vm-script.js";
    let base: &'static dyn FS = &**Box::leak(Box::new(Arc::clone(base)));
    let options = P::new(CompilerOptions {
        allow_js: Tristate::True,
        no_lib: Tristate::True,
        no_emit: Tristate::True,
        target: ScriptTarget::ES_NEXT,
        types: Some(Vec::new()),
        ..Default::default()
    });
    let check = |code: &str| {
        let text = code.to_string();
        // (one program for each: the scripts of one program would share a global scope)
        let fs: Arc<dyn FS> = Arc::new(tsrs_vfs::wrapvfs::wrap(base, tsrs_vfs::wrapvfs::Replacements {
            file_exists: Some(Box::new(|p| p == PATH || base.file_exists(p))),
            read_file: Some(Box::new(move |p| if p == PATH { Some(text.clone()) } else { base.read_file(p) })),
            ..Default::default()
        }));
        let config = tsrs_tsoptions::new_parsed_command_line(options, vec![PATH.into()], Vec::new(), Default::default());
        let host = tsrs_compiler::new_cached_fs_compiler_host("/", fs, &tsrs_vfs::bundled::embed::lib_path(), None, None, None);
        let mut opts = tsrs_compiler::ProgramOptions::new(P::new(config), host);
        opts.single_threaded = Tristate::True;
        let program = tsrs_compiler::new_program(opts);
        let Some(&file) = program.source_files().iter().find(|f| f.file_name() == PATH) else { return false };
        let ctx = tsrs_compiler::Context::default();
        // (`// @ts-nocheck` turns the errors off)
        file.check_js_directive().is_none()
            && file.external_module_indicator().is_none()
            && file.js_diagnostics().is_empty()
            && program.get_syntactic_diagnostics(&ctx, Some(file)).is_empty()
            && program.get_semantic_diagnostics(&ctx, Some(file)).is_empty()
            && !program.get_type_checker_for_file(&ctx, file).get_diagnostics_exported(&ctx, file).iter().chain(file.bind_diagnostics()).any(|d| match d.code() {
                DUPLICATE => !d.pos().is_some_and(|p| may_share_name(file, crate::diag::skip_trivia(file.text(), p as usize))),
                code => EARLY_ERRORS.contains(&code) || REGEXP_ERRORS.contains(&code),
            })
    };
    codes.iter().map(|c| check(&c.0)).collect()
}

/// The registration of one valid script: `__tsn_register("<code>", function (__tsn_ctx, __tsn_free) { … });`, or None when it
/// is not compiled. The function's `this` is the context (hir_vm.rs).
fn script(code: &str) -> Option<String> {
    let sf = parse("/vm-script.js", code);
    if !sf.diagnostics().is_empty() || !sf.js_diagnostics().is_empty() || sf.external_module_indicator().is_some() {
        return None;
    }
    let stmts = sf.as_node().statements();
    // the directive prologue stays first in the function (a "use strict" there makes the script strict)
    let ndir = stmts.iter().take_while(|s| s.kind() == Kind::ExpressionStatement && s.expression().is_some_and(|x| x.kind() == Kind::StringLiteral)).count();
    let directives = if ndir == 0 { 0 } else { end(stmts[ndir - 1]) };
    // ... and gives the script's value until an expression statement does
    let value = stmts[..ndir].last().and_then(|s| s.expression()).map_or(String::new(), |x| format!(" = {}", &code[start(code, x)..end(x)]));
    let mut rw = Rewrite { refused: redeclares(stmts, true), ..Default::default() };
    let at = At { own: true, var: true, strict: strict_prologue(stmts) };
    for &s in stmts {
        rw.visit(code, s, at);
    }
    if rw.refused {
        return None;
    }
    rw.completion(code, &stmts[ndir..]);
    let mut prologue = String::new();
    let mut seen = FxHashSet::default();
    for v in &rw.vars {
        // (a built-in is there already: `var Math;` leaves it)
        if !is_builtin(v) && v != "globalThis" && seen.insert(v.as_str()) {
            prologue.push_str(&format!("__tsn_free({}, {});", quote(v), how(v, DECLARE)));
        }
    }
    // `__tsn_fn<i>`'s initializer is the one place where a function's name is the declaration, not the context's property
    // (hir_vm.rs vm_free)
    for (i, f) in rw.funcs.iter().enumerate() {
        prologue.push_str(&format!("let {FN_PREFIX}{i} = {f};__tsn_free({}, {});__tsn_ctx.{f} = {FN_PREFIX}{i};", quote(f), how(f, DECLARE)));
    }
    let body = rw.apply(code, directives)?;
    let text = format!("__tsn_register({}, function (__tsn_ctx, __tsn_free) {{{}\nlet {VALUE}{value};{prologue}\n{body}\n;return {VALUE};\n}});\n", quote(code), &code[..directives]);
    // the function must also be valid code of a module (strict mode syntax: the generated file is one)
    let m = parse("/vm-scripts.mjs", &format!("import {{ register as __tsn_register }} from \"{SPEC}\";\n{text}"));
    if !m.diagnostics().is_empty() || !m.js_diagnostics().is_empty() {
        return None;
    }
    Some(text)
}

/// The generated module for `codes` in directory `dir`: (path, text), or None when no script can be compiled. Records the
/// path for `is_script_file`.
pub fn generate(dir: &str, codes: &[Code], fs: &Arc<dyn FS>) -> Option<(String, String)> {
    let parts: Vec<String> = codes.iter().zip(valid(fs, codes)).filter(|c| c.1).filter_map(|c| script(&c.0.0)).collect();
    if parts.is_empty() {
        return None;
    }
    let path = format!("{}/{FILE_NAME}", dir.trim_end_matches('/'));
    if std::path::Path::new(&path).exists() {
        return None;
    }
    let mut text = format!("// node:vm scripts of the program's string literals (generated by tsn: src/vmscripts.rs)\nimport {{ register as __tsn_register }} from \"{SPEC}\";\n");
    for p in parts {
        text.push_str(&p);
    }
    let _ = FILE.set((path.clone(), codes.iter().filter(|c| c.1).map(|c| c.0.clone()).collect()));
    Some((path, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_sorted() {
        let mut v = BUILTINS.to_vec();
        v.sort();
        assert_eq!(v, BUILTINS);
    }

    #[test]
    fn node_globals_sorted() {
        let mut v = NODE_GLOBALS.to_vec();
        v.sort();
        assert_eq!(v, NODE_GLOBALS);
    }

    /// The rewritten body of a script
    fn body(code: &str) -> String {
        let s = script(code).unwrap_or_else(|| panic!("not compiled: {code}"));
        let (_, s) = s.split_once("\nlet __tsn_cv").unwrap();
        let (_, s) = s.split_once('\n').unwrap();
        s.strip_suffix("\n;return __tsn_cv;\n});\n").unwrap().to_string()
    }

    #[test]
    fn rewrites() {
        assert_eq!(body("a + b"), "__tsn_cv = (a + b);");
        assert_eq!(body("a; b;"), "a; __tsn_cv = (b);");
        assert_eq!(body("var a = 1, b, {c} = o; b"), "void ( a = 1, 0, {c} = o); __tsn_cv = (b);");
        assert_eq!(body("var a\n(b)"), "void ( 0);\n__tsn_cv = ((b));");
        assert_eq!(body("for (var k in o) k"), "{__tsn_cv = void 0;for ( k in o) __tsn_cv = (k);}");
        assert_eq!(body("(function () {})"), "__tsn_cv = (0, (function () {}));");
        assert_eq!(body("x = () => this"), "__tsn_cv = (x = () => this);");
        let s = script("var a = 1, Math, URL; function f() { return this; } f").unwrap();
        assert!(s.contains("__tsn_free(\"a\", 3);__tsn_free(\"URL\", 11);let __tsn_fn0 = f;__tsn_free(\"f\", 3);__tsn_ctx.f = __tsn_fn0;"), "{s}");
        let s = script("\"use strict\"; a").unwrap();
        assert!(s.starts_with("__tsn_register(\"\\\"use strict\\\"; a\", function (__tsn_ctx, __tsn_free) {\"use strict\";\nlet __tsn_cv = \"use strict\";"), "{s}");
        assert!(script("'a'; 'b'").unwrap().contains("let __tsn_cv = 'b';"));
    }

    #[test]
    fn completion_values() {
        assert_eq!(body("7; if (a) 9"), "7; {__tsn_cv = void 0;if (a) __tsn_cv = (9);}");
        assert_eq!(body("if (a) 1; else 2"), "if (a) __tsn_cv = (1); else __tsn_cv = (2);");
        assert_eq!(body("try { 1 } finally { 2 }"), "try { __tsn_cv = (1); } finally { 2 }");
        assert_eq!(
            body("do { try { 1 } finally { if (a) { 2; break } } } while (b)"),
            "{__tsn_cv = void 0;do { try { __tsn_cv = (1); } finally {let __tsn_sv = __tsn_cv; if (a) { __tsn_cv = (2); break } ;__tsn_cv = __tsn_sv;} } while (b)}"
        );
        assert_eq!(body("l: for (;;) { 1; continue l }"), "{__tsn_cv = void 0;l: for (;;) { __tsn_cv = (1); continue l }}");
        assert_eq!(body("l: { 1; break l; }"), "l: { __tsn_cv = (1); break l; }");
    }

    #[test]
    fn refusals() {
        for c in [
            "eval('1')", "with (o) x", "return 1", "arguments", "new.target", "import('x')", "1 +", "}", "export {}", "var __tsn_cv", "010", "for (var k = 1 in o);",
            "@d class A {}", "<a/>", "{ function f() {} }", "if (a) function f() {}", "function g() { { function h() {} } }", "l: function f() {}",
            "'use strict'; if (a) function f() {}", "function f(this) {}", "this. #b", "class A { #a } this.#a", "class A<> {}", "for (i = 0 in {}) ;", "for (([a]) of b) ;", "'use strict'; { function f() {} function f() {} }", "'use strict'; { function f() {} var f }", "'use strict'; { function f() {} { var f } }", "class A {} { var A }", "switch (a) { case 1: class A {} default: var A }", "f<>()", "function f<>() {}", "({ __proto__: a, '__proto__': b })", "try {} catch ([e]) { var e }", "class A { x = arguments }",
            "await 1", "for await (a of b) ;", "async (a = await 1) => a", "function f(a) { a = 1; return arguments[0] }", "function f(a) { arguments[0] = 1; return a }",
            "function f(a) { g(arguments); return a }", "function f(a) { [].shift.call(arguments) }", "function f() { return arguments.callee }",
        ] {
            assert!(script(c).is_none(), "{c}");
        }
        for c in ["function f() { return arguments[0] }", "try {} catch (e) { var e }", "'use strict'; { function f() {} } var f", "function f() {} { var f }", "let a; (function () { var a })", "function f() {} function f() {}", "for ((a) in b) ; for (a.b of c) ; for ([a] of b) ;", "class A { x = function () { return arguments } }", "function f(a) { return g.apply(this, arguments) + arguments.length }", "function f(a) { 'use strict'; a = 1; return arguments[0] }",
            "async function f() { await 1; for await (a of b) ; }", "'use strict'; { function f() {} }", "function g() { function h() {} }", "class A { m() { { function f() {} } } }"] {
            assert!(script(c).is_some(), "{c}");
        }
    }

    #[test]
    fn early_errors() {
        let fs: Arc<dyn FS> = Arc::new(tsrs_vfs::osvfs::fs());
        let check = |c: &str| valid(&fs, &[(c.to_string(), false)])[0];
        for c in [
            "let yy; var yy;", "var a; let a", "let a, a", "{ let x; { var x } }", "break;", "while (1) { function f() { break } }", "continue", "l: l: ;", "break l", "class A {} var A", "class A { #a; #a }", "const c;", "1 = 2", "a?.b = 1", "++1",
            "function f(a) { let a }", "(a, a) => 1", "'use strict'; function f(a, a) {}", "function f(a = 1) { 'use strict' }", "'use strict'; delete x", "'use strict'; eval = 1", "class A { m() { this.#b } }",
            "class A { constructor() { super() } }", "class A { constructor() {} constructor() {} }", "/(/", "/a/gg", "throw\n1", "x; let x", "// @ts-nocheck\nlet a; let a", "// @ts-ignore\nlet a; let a", "let x: number", "export {}",
        ] {
            assert!(!check(c), "{c}");
        }
        for c in ["var a; var a; function a() {}", "function g() { var a; function a() {} }", "var { a } = o; function a() {}", "function f(a) { var a }", "try {} catch (e) { var e }", "l: for (;;) { break l }", "nope(1).x = this.y", "({ a: 1, a: 2 })", "f; function f() {} let g = () => h; let h", "/a(?<n>b)?/gi", "class A extends B { constructor() { super() } }"] {
            assert!(check(c), "{c}");
        }
    }
}
