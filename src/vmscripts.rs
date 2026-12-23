//! node:vm code known at compile time (lib/node/vm.ts). A tsn program has no JavaScript engine, but the code a program
//! hands to node:vm is often a string literal: `vm.runInContext("…", ctx)`, `new vm.Script("…")`. Each such text is
//! compiled with the program, as the body of a function of the context's global object, in a generated module that
//! registers it under its exact text (lib/node/internal/vm_scripts.ts) and runs before the program. node:vm finds a script
//! by its text at run time. Of any other text, only `this` or one identifier runs (lib/node/internal/vm_scripts.ts
//! `simple`: the free-name lookup of hir_vm.rs at run time); the rest stays a run-time refusal (ERR_TSN_UNSUPPORTED).
//!
//! The literals are collected by name (a call or `new` of runInContext / runInNewContext / runInThisContext / Script /
//! createScript with a string literal first argument): a text compiled for a call that is not node:vm's only costs its
//! code. The script is rewritten as a sloppy function body (hir_vm.rs lowers the rest):
//! - its names that no declaration of the script gives are properties of the context (hir_vm.rs);
//! - `this` outside its functions is the context;
//! - a top-level `var` is a property of the context (`var a = 1, b` → `void (a = 1, b)`, the names defined first), a
//!   top-level function declaration too (assigned when the script starts);
//! - the completion value is the value of the last expression statement run outside its functions.
//!
//! Not as in Node: top-level `let` / `const` / `class` stay the script's own (a later script of the same context does not
//! see them); a function declared in a block is not also a property of the context. A script that uses what this
//! cannot express (`eval`, `with`, `arguments` / `return` / `new.target` / `super` outside functions, `import`, a text that
//! is not a valid script, or not valid in a module function) is not compiled.
use rustc_hash::FxHashSet;
use std::sync::OnceLock;
use tsrs_ast::{Kind, Node, NodeFlags, SourceFile};
use tsrs_core::P;

/// The specifier the generated module imports the registry by (nodelib.rs maps it to lib/node/internal/vm_scripts.ts).
use crate::nodelib::VM_SCRIPTS_SPEC as SPEC;
/// The name of the generated module's file, in the project's directory (no such file exists there: decorators.rs's way).
pub const FILE_NAME: &str = ".tsn-vm-scripts.mjs";

/// Reserved words of strict code only: a sloppy script may name a variable so, the generated (strict) module may not.
const STRICT_RESERVED: &[&str] = &["implements", "interface", "let", "package", "private", "protected", "public", "static", "yield"];

const CALLEES: &[&str] =&["runInContext", "runInNewContext", "runInThisContext", "Script", "createScript"];

/// The ECMAScript globals of a new V8 context that tsn has (lib/node/vm.ts installs them on a DONT_CONTEXTIFY global):
/// a script's free name that the context object does not have reads the program's built-in of that name (hir_vm.rs).
/// Sorted. lib/node/internal/vm_scripts.ts has the same names for code known only at run time.
pub const BUILTINS: &[&str] = &[
    "AggregateError", "Array", "ArrayBuffer", "BigInt", "BigInt64Array", "BigUint64Array", "Boolean", "DataView", "Date", "Error",
    "EvalError", "FinalizationRegistry", "Float32Array", "Float64Array", "Function", "Infinity", "Int16Array", "Int32Array",
    "Int8Array", "Intl", "Iterator", "JSON", "Map", "Math", "NaN", "Number", "Object", "Promise", "Proxy", "RangeError",
    "ReferenceError", "Reflect", "RegExp", "Set", "SharedArrayBuffer", "String", "Symbol", "SyntaxError", "TypeError", "URIError", "Uint16Array",
    "Uint32Array", "Uint8Array", "Uint8ClampedArray", "WeakMap", "WeakRef", "WeakSet", "decodeURI", "decodeURIComponent",
    "encodeURI", "encodeURIComponent", "escape", "isFinite", "isNaN", "parseFloat", "parseInt", "undefined", "unescape",
];

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.binary_search(&name).is_ok()
}

static FILE: OnceLock<String> = OnceLock::new();

/// The generated module's path, once `generate` made one.
pub fn file() -> Option<&'static str> {
    FILE.get().map(String::as_str)
}

pub fn is_script_file(name: &str) -> bool {
    FILE.get().is_some_and(|f| f == name)
}

fn walk(n: P<Node>, f: &mut dyn FnMut(P<Node>)) {
    f(n);
    n.for_each_child(&mut |c| {
        walk(c, f);
        false
    });
}

/// The texts of the string literals the files pass as node:vm code (sorted, each once).
pub fn literals(files: &[P<SourceFile>]) -> Vec<String> {
    let mut out = Vec::new();
    for &sf in files {
        if crate::nodelib::is_lib_file(sf) || !CALLEES.iter().any(|c| sf.text().contains(c)) {
            continue;
        }
        walk(sf.as_node(), &mut |n| {
            let (callee, args) = match n.kind() {
                Kind::CallExpression => {
                    let c = n.as_call_expression();
                    (c.expression, c.arguments.nodes())
                }
                Kind::NewExpression => {
                    let c = n.as_new_expression();
                    (c.expression, c.arguments.map(|l| l.nodes()).unwrap_or(&[]))
                }
                _ => return,
            };
            let name = match callee.kind() {
                Kind::Identifier => callee,
                Kind::PropertyAccessExpression => callee.as_property_access_expression().name,
                _ => return,
            };
            if !CALLEES.contains(&name.text()) {
                return;
            }
            if let Some(&a) = args.first()
                && matches!(a.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)
            {
                out.push(a.text().to_string());
            }
        });
    }
    out.sort();
    out.dedup();
    out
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

/// `this`, `arguments`, `new.target` and `super` belong to these (an arrow function uses its outer one's)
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

#[derive(Default)]
struct Rewrite {
    /// (offset, replaced length, text); insertions sort before a replacement at the same offset
    edits: Vec<(usize, usize, String)>,
    vars: Vec<String>,
    funcs: Vec<String>,
    refused: bool,
}

impl Rewrite {
    /// `this_top`: n is outside the script's functions as for `this`; `var_top`: as for `var` (arrows count)
    fn visit(&mut self, text: &str, n: P<Node>, this_top: bool, var_top: bool, directives: usize) {
        if self.refused {
            return;
        }
        match n.kind() {
            Kind::Identifier if !is_property_name(n) => {
                let t = n.text();
                if t == "eval"|| t.starts_with("__tsn_") || (t == "arguments" && this_top) || STRICT_RESERVED.contains(&t) {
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
            // a SyntaxError in Node; reaching code generation, it would fail the program's build (compile.rs)
            Kind::Decorator => self.refused = true,
            Kind::ReturnStatement if var_top => self.refused = true,
            Kind::MetaProperty | Kind::SuperKeyword if this_top => self.refused = true,
            Kind::CallExpression if n.as_call_expression().expression.kind() == Kind::ImportKeyword => self.refused = true,
            Kind::ThisKeyword if this_top => self.edits.push((start(text, n), 4, "__tsn_ctx".into())),
            Kind::ExpressionStatement if var_top && start(text, n) >= directives => {
                let e = n.expression().unwrap();
                self.edits.push((start(text, e), 0, "__tsn_cv = (".into()));
                self.edits.push((end(e), 0, ")".into()));
            }
            Kind::FunctionDeclaration if n.parent().is_some_and(|p| p.kind() == Kind::SourceFile) => {
                match n.name() {
                    Some(x) => self.funcs.push(x.text().to_string()),
                    None => self.refused = true,
                }
            }
            Kind::VariableDeclarationList if var_top && !n.flags().intersects(NodeFlags::BlockScoped) => {
                let decls = n.as_variable_declaration_list().declarations.nodes();
                for &d in decls {
                    bound_names(d, &mut self.vars);
                }
                let at = start(text, n);
                if !text[at..].starts_with("var") {
                    self.refused = true;
                    return;
                }
                let head = n.parent().is_some_and(|p| matches!(p.kind(), Kind::ForInStatement | Kind::ForOfStatement));
                if head {
                    // `for (var x in o)` → `for (x in o)`
                    if decls.iter().any(|d| d.initializer().is_some()) {
                        self.refused = true;
                        return;
                    }
                    self.edits.push((at, 3, String::new()));
                } else {
                    // `var a = 1, b` → `void (a = 1, b)` (`void`: no completion value, and no ASI hazard after the line before)
                    self.edits.push((at, 3, "void (".into()));
                    self.edits.push((end(n), 0, ")".into()));
                }
            }
            _ => {}
        }
        let k = n.kind();
        let (this_top, var_top) = (this_top && !own_this(k), var_top && !is_fn(k));
        n.for_each_child(&mut |c| {
            self.visit(text, c, this_top, var_top, directives);
            false
        });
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

/// The registration of one script: `register("<code>", function (__tsn_ctx) { … });`, or None when it is not compiled.
fn script(code: &str) -> Option<String> {
    let sf = parse("/vm-script.js", code);
    if !sf.diagnostics().is_empty() || !sf.js_diagnostics().is_empty() || sf.external_module_indicator().is_some() {
        return None;
    }
    let stmts = sf.as_node().statements();
    // the directive prologue stays first in the function (a "use strict" there makes the script strict)
    let ndir = stmts.iter().take_while(|s| s.kind() == Kind::ExpressionStatement && s.expression().is_some_and(|x| x.kind() == Kind::StringLiteral)).count();
    let directives = if ndir == 0 { 0 } else { end(stmts[ndir - 1]) };
    let mut rw = Rewrite::default();
    rw.visit(code, sf.as_node(), true, true, directives);
    if rw.refused {
        return None;
    }
    rw.edits.sort_by_key(|e| (e.0, e.1));
    let mut body = String::new();
    let mut at = directives;
    for (off, len, t) in &rw.edits {
        if *off < at {
            return None; // overlapping edits: not expected
        }
        body.push_str(&code[at..*off]);
        body.push_str(t);
        at = off + len;
    }
    body.push_str(&code[at..]);
    let mut prologue = String::new();
    let mut seen = FxHashSet::default();
    for v in &rw.vars {
        if seen.insert(v.as_str()) {
            prologue.push_str(&format!("if (!({} in __tsn_ctx)) __tsn_ctx.{v} = void 0;", quote(v)));
        }
    }
    for f in &rw.funcs {
        prologue.push_str(&format!("__tsn_ctx.{f} = {f};"));
    }
    let text = format!("__tsn_register({}, function (__tsn_ctx) {{{}\nlet __tsn_cv;{prologue}\n{body}\n;return __tsn_cv;\n}});\n", quote(code), &code[..directives]);
    // the function must also be valid code of a module (strict mode syntax: the generated file is one)
    let m = parse("/vm-scripts.mjs", &format!("import {{ register as __tsn_register }} from \"{SPEC}\";\n{text}"));
    if !m.diagnostics().is_empty() || !m.js_diagnostics().is_empty() {
        return None;
    }
    Some(text)
}

/// The generated module for `codes` in directory `dir`: (path, text), or None when no script can be compiled. Records the
/// path for `is_script_file`.
pub fn generate(dir: &str, codes: &[String]) -> Option<(String, String)> {
    let parts: Vec<String> = codes.iter().filter_map(|c| script(c)).collect();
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
    let _ = FILE.set(path.clone());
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
    fn rewrites() {
        let s = script("var a = 1, b; function f() { return this; } a + b; this.x = f").unwrap();
        assert!(s.contains("void ( a = 1, b)"), "{s}");
        assert!(s.contains("__tsn_cv = (a + b)"), "{s}");
        assert!(s.contains("__tsn_cv = (__tsn_ctx.x = f)"), "{s}");
        assert!(s.contains("return this;"), "{s}");
        assert!(s.contains("__tsn_ctx.f = f;"), "{s}");
        assert!(s.contains("if (!(\"a\" in __tsn_ctx)) __tsn_ctx.a = void 0;"), "{s}");
        let s = script("\"use strict\"; for (var k in o) x = () => this").unwrap();
        assert!(s.starts_with("__tsn_register(\"\\\"use strict\\\"; for (var k in o) x = () => this\", function (__tsn_ctx) {\"use strict\";"), "{s}");
        assert!(s.contains("for ( k in o) __tsn_cv = (x = () => __tsn_ctx)"), "{s}");
    }

    #[test]
    fn refusals() {
        for c in ["eval('1')", "with (o) x", "return 1", "arguments", "new.target", "import('x')", "1 +", "}", "export {}", "var __tsn_cv", "010", "for (var k = 1 in o);", "@d class A {}"] {
            assert!(script(c).is_none(), "{c}");
        }
        assert!(script("function f() { return arguments[0] }").is_some());
    }
}
