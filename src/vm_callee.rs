//! Which calls hand code to node:vm (src/vmscripts.rs): the callee must resolve, through the scopes of its own file, to an
//! import or `require` of `node:vm`. Followed: named, default and namespace imports, `import vm = require("vm")`,
//! `require("vm")`, `process.getBuiltinModule("vm")`, `await import("vm")`, the interop helpers TypeScript, Babel and
//! esbuild put around a `require`, and variables that hold one of these or a member of it (`const { Script: S } = vm`,
//! `const run = vm.runInContext`) and are never assigned again. A method of the same name on any other object, a local
//! that shadows the import and a value from another module of the program are not node:vm's here: such a call's string
//! stays out of the program, and if it does reach node:vm, node:vm refuses it when it runs.
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_core::P;

/// The exports whose first argument is code, and whether that code may run in the program's own context.
const CODE: &[(&str, bool)] = &[("Script", true), ("createScript", true), ("runInContext", false), ("runInNewContext", false), ("runInThisContext", true)];

/// Calls that return their argument's module, or a namespace object with the same members (and it as `default`).
const INTEROP: &[&str] = &["__importDefault", "__importStar", "__toESM", "_interopRequireDefault", "_interopRequireWildcard"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Value {
    Module,
    Export(&'static str, bool),
}

fn is_vm(spec: P<Node>) -> bool {
    matches!(spec.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) && matches!(spec.text(), "vm" | "node:vm")
}

fn export(name: &str) -> Option<Value> {
    if name == "default" {
        return Some(Value::Module);
    }
    CODE.iter().find(|x| x.0 == name).map(|x| Value::Export(x.0, x.1))
}

fn member(object: Option<Value>, name: &str) -> Option<Value> {
    object.filter(|&v| v == Value::Module).and_then(|_| export(name))
}

/// The expression inside parentheses and type-only wrappers, and the last operand of `(0, x)` (how compiled CommonJS calls
/// an import without a receiver).
fn bare(mut n: P<Node>) -> P<Node> {
    loop {
        n = match n.kind() {
            Kind::ParenthesizedExpression | Kind::AsExpression | Kind::SatisfiesExpression | Kind::NonNullExpression | Kind::TypeAssertionExpression => n.expression().unwrap(),
            Kind::BinaryExpression if n.as_binary_expression().operator_token.kind() == Kind::CommaToken && n.as_binary_expression().left.kind() == Kind::NumericLiteral => n.as_binary_expression().right.get(),
            _ => return n,
        }
    }
}

/// The declaration that `name`, used at `at`, refers to in its file. None: no declaration (a global), or one of several.
fn declaration(at: P<Node>, name: &str) -> Result<P<Node>, bool> {
    let mut cur = Some(at);
    while let Some(n) = cur {
        // a named function or class expression, a namespace and an enum bind names of their own
        if matches!(n.kind(), Kind::FunctionExpression | Kind::ClassExpression) && n.name().is_some_and(|x| x != at && x.text() == name) {
            return Err(true);
        }
        if matches!(n.kind(), Kind::ModuleDeclaration | Kind::EnumDeclaration) && n.symbol().and_then(|s| s.exports()).is_some_and(|t| t.get().get(name).is_some()) {
            return Err(true);
        }
        if let Some(s) = n.locals().and_then(|t| t.get().get(name)) {
            return match s.declarations()[..] {
                [d] => Ok(d),
                _ => Err(true),
            };
        }
        cur = n.parent();
    }
    Err(false)
}

/// Whether some code of the file may store to a variable called `name` (any variable of that name: an over-approximation).
fn assigned(file: P<SourceFile>, name: &str) -> bool {
    fn target(n: P<Node>, name: &str) -> bool {
        let n = bare(n);
        match n.kind() {
            Kind::Identifier => n.text() == name,
            Kind::ObjectLiteralExpression | Kind::ArrayLiteralExpression => mentions(n, name),
            _ => false,
        }
    }
    fn mentions(n: P<Node>, name: &str) -> bool {
        (n.kind() == Kind::Identifier && n.text() == name) || n.for_each_child(&mut |c| mentions(c, name))
    }
    fn walk(n: P<Node>, name: &str) -> bool {
        let here = match n.kind() {
            Kind::BinaryExpression => tsrs_ast::is_assignment_operator(n.as_binary_expression().operator_token.kind()) && target(n.as_binary_expression().left, name),
            Kind::PrefixUnaryExpression => matches!(n.as_prefix_unary_expression().operator, Kind::PlusPlusToken | Kind::MinusMinusToken) && target(n.as_prefix_unary_expression().operand, name),
            Kind::PostfixUnaryExpression => target(n.as_postfix_unary_expression().operand, name),
            Kind::ForInStatement | Kind::ForOfStatement => n.initializer().is_some_and(|i| target(i, name)),
            _ => false,
        };
        here || n.for_each_child(&mut |c| walk(c, name))
    }
    walk(file.as_node(), name)
}

fn declared_value(file: P<SourceFile>, d: P<Node>, depth: u32) -> Option<Value> {
    let from = |import: Option<P<Node>>| import.and_then(|i| i.module_specifier()).is_some_and(is_vm).then_some(Value::Module);
    match d.kind() {
        // import vm from / import { x as y } from / import * as vm from
        Kind::ImportClause => from(d.parent()),
        Kind::NamespaceImport => from(d.parent()?.parent()),
        Kind::ImportSpecifier => member(from(d.parent()?.parent()?.parent()), d.property_name().or(d.name())?.text()),
        Kind::ImportEqualsDeclaration => {
            let r = d.as_import_equals_declaration().module_reference;
            (r.kind() == Kind::ExternalModuleReference && is_vm(r.expression()?)).then_some(Value::Module)
        }
        Kind::VariableDeclaration if d.name()?.kind() == Kind::Identifier && !assigned(file, d.name()?.text()) => value(file, d.initializer()?, depth + 1),
        // const { runInContext: run } = vm (one level, no default)
        Kind::BindingElement if d.name()?.kind() == Kind::Identifier && d.initializer().is_none() && d.as_binding_element().dot_dot_dot_token().is_none() && !assigned(file, d.name()?.text()) => {
            let key = d.property_name().or(d.name())?;
            let v = d.parent().filter(|p| p.kind() == Kind::ObjectBindingPattern)?.parent().filter(|p| p.kind() == Kind::VariableDeclaration)?;
            matches!(key.kind(), Kind::Identifier | Kind::StringLiteral).then_some(())?;
            member(value(file, v.initializer()?, depth + 1), key.text())
        }
        _ => None,
    }
}

/// What the expression is of node:vm: the module, one of its exports that takes code, or (None) neither.
fn value(file: P<SourceFile>, n: P<Node>, depth: u32) -> Option<Value> {
    if depth > 16 {
        return None; // `const a = b, b = a`
    }
    let n = bare(n);
    let free = |x: P<Node>, name: &str| x.kind() == Kind::Identifier && x.text() == name && declaration(x, name) == Err(false);
    match n.kind() {
        Kind::Identifier => declared_value(file, declaration(n, n.text()).ok()?, depth),
        Kind::PropertyAccessExpression => {
            let p = n.as_property_access_expression();
            member(value(file, p.expression, depth + 1), p.name.text())
        }
        Kind::ElementAccessExpression => {
            let p = n.as_element_access_expression();
            let k = p.argument_expression;
            matches!(k.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral).then_some(())?;
            member(value(file, p.expression, depth + 1), k.text())
        }
        Kind::AwaitExpression => {
            let c = bare(n.expression()?);
            (c.kind() == Kind::CallExpression && c.as_call_expression().expression.kind() == Kind::ImportKeyword && c.as_call_expression().arguments.nodes().first().is_some_and(|&a| is_vm(a))).then_some(Value::Module)
        }
        Kind::CallExpression => {
            let c = n.as_call_expression();
            let &[a] = c.arguments.nodes() else { return None };
            let callee = bare(c.expression);
            let name = match callee.kind() {
                Kind::Identifier => callee.text(),
                Kind::PropertyAccessExpression => callee.as_property_access_expression().name.text(),
                _ => return None,
            };
            if INTEROP.contains(&name) {
                return value(file, a, depth + 1).filter(|&v| v == Value::Module);
            }
            let loads = free(callee, "require") || (name == "getBuiltinModule" && callee.expression().is_some_and(|o| free(o, "process")));
            (loads && is_vm(a)).then_some(Value::Module)
        }
        _ => None,
    }
}

/// The code a call or `new` expression gives node:vm as a string literal, and whether it may run in the program's own context.
pub fn code_literal(file: P<SourceFile>, n: P<Node>) -> Option<(P<Node>, bool)> {
    let (callee, args) = match n.kind() {
        Kind::CallExpression => (n.as_call_expression().expression, n.as_call_expression().arguments.nodes()),
        Kind::NewExpression => (n.as_new_expression().expression, n.as_new_expression().arguments.map(|l| l.nodes()).unwrap_or(&[])),
        _ => return None,
    };
    let &a = args.first()?;
    matches!(a.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral).then_some(())?;
    match value(file, callee, 0)? {
        Value::Export(_, own) => Some((a, own)),
        Value::Module => None,
    }
}

#[cfg(test)]
mod tests {
    fn found(name: &str, text: &str) -> Vec<String> {
        let sf = crate::vmscripts::parse(name, text);
        crate::vmscripts::literals(&[sf]).into_iter().map(|c| c.0).collect()
    }

    #[test]
    fn bindings_of_the_module() {
        for text in [
            "import * as vm from 'node:vm'; vm.runInNewContext('x')",
            "import vm from 'vm'; new vm.Script('x')",
            "import vm, { constants } from 'vm'; vm.runInThisContext(`x`)",
            "import { runInContext as run } from 'node:vm'; run('x', c)",
            "import { default as v } from 'node:vm'; v['runInContext']('x', c)",
            "import * as vm from 'node:vm'; (vm as any).createScript('x')",
            "import * as vm from 'node:vm'; const { Script: S } = vm; new S('x')",
            "import * as vm from 'node:vm'; const run = vm.runInContext, again = run; again('x', c)",
            "import vm = require('vm'); vm.runInNewContext('x')",
            "const vm = require('vm'); function f() { return vm.runInNewContext('x'); }",
            "var { runInNewContext } = require('node:vm'); runInNewContext('x')",
            "const v = __importDefault(require('vm')); v.default.runInNewContext('x')",
            "const v = tslib_1.__importStar(require('vm')); (0, v.runInNewContext)('x')",
            "const vm = process.getBuiltinModule('node:vm'); vm.runInNewContext('x')",
            "const vm = await import('node:vm'); vm.runInNewContext('x'); export {}",
        ] {
            assert_eq!(found("/a.ts", text), ["x"], "{text}");
        }
    }

    #[test]
    fn other_objects() {
        for text in [
            "import * as vm from 'node:vm'; const other = { Script(s) {} }; other.Script('x')",
            "import * as vm from 'node:vm'; class Script {} new Script('x')",
            "import * as vm from 'node:vm'; function f(vm) { vm.runInNewContext('x') }",
            "import * as vm from 'node:vm'; { const vm = o; vm.runInNewContext('x') }",
            "import * as vm from 'node:vm'; (function vm() { vm.runInNewContext('x') })",
            "import * as vm from 'node:vm'; namespace N { export const vm = o; vm.runInNewContext('x') }",
            "import * as vm from 'other'; vm.runInNewContext('x')",
            "import { runInContext } from './vm'; runInContext('x', c)",
            "import * as vm from 'node:vm'; vm.compileFunction('x'); vm.isContext('x'); vm.constants.Script('x')",
            "let vm = require('vm'); vm = o; vm.runInNewContext('x')",
            "let vm = require('vm'); ({ vm } = o); vm.runInNewContext('x')",
            "var vm = require('vm'); var vm = o; vm.runInNewContext('x')",
            "function g(require) { const vm = require('vm'); vm.runInNewContext('x') }",
            "const { runInNewContext = f } = require('vm'); runInNewContext('x')",
            "const { constants: { Script } } = require('vm'); new Script('x')",
            "const { ...rest } = require('vm'); rest('x')",
            "const a = b, b = a; a.Script('x')",
            "import * as vm from 'node:vm'; vm.runInNewContext('x' + y); vm.runInNewContext(`x${y}`)",
        ] {
            assert_eq!(found("/a.ts", text), [""; 0], "{text}");
        }
    }

    #[test]
    fn own_context() {
        let sf = crate::vmscripts::parse("/a.ts", "import * as vm from 'vm'; vm.runInNewContext('a'); vm.runInThisContext('b'); vm.runInNewContext('b'); new vm.Script('c')");
        assert_eq!(crate::vmscripts::literals(&[sf]), [("a".to_string(), false), ("b".to_string(), true), ("c".to_string(), true)]);
    }
}
