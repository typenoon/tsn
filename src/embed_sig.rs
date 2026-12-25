//! Embedding ABI declarations on the original TypeScript entry. Only called
//! for embedding builds, before any transform can erase type annotations.
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_core::P;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    Number, Boolean, Void, Handle, String,
    U8, U8Clamped, I8, U16, I16, U32, I32, F32, F64,
}

/// Built-in views in element kind order (rt/tsn2_bytes.h, TSN2_EK_*).
pub const VIEWS: [(&str, Ty); 9] = [
    ("Int8Array", Ty::I8),
    ("Uint8Array", Ty::U8),
    ("Uint8ClampedArray", Ty::U8Clamped),
    ("Int16Array", Ty::I16),
    ("Uint16Array", Ty::U16),
    ("Int32Array", Ty::I32),
    ("Uint32Array", Ty::U32),
    ("Float32Array", Ty::F32),
    ("Float64Array", Ty::F64),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub params: Vec<Ty>,
    pub result: Ty,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Api {
    pub exports: Vec<Signature>,
    pub imports: Vec<Signature>,
}

fn error(file: P<SourceFile>, at: P<Node>, message: &str) -> String {
    let (line, col) = crate::hir::line_col(file.text(), at.pos().source_offset().unwrap_or(0) as usize);
    format!("{}:{line}:{col}: embedding ABI: {message}", file.file_name())
}

// None means ambiguous. Only check names used in the ABI. A private helper
// may have overloads, and type declarations can legitimately merge.
type Bindings = FxHashMap<&'static str, Option<P<Node>>>;

fn bindings(file: P<SourceFile>) -> Bindings {
    let mut names = Bindings::default();
    let mut add = |d: P<Node>| {
        if let Some(id) = d.name().filter(|n| n.kind() == Kind::Identifier) {
            names.entry(id.text()).and_modify(|v| *v = None).or_insert(Some(d));
        }
    };
    for &s in file.as_node().statements() {
        match s.kind() {
            Kind::VariableStatement => {
                for &d in s.as_variable_statement().declaration_list.as_variable_declaration_list().declarations.nodes() {
                    for binding in crate::hir::pattern::binding_decls(d) {
                        add(binding);
                    }
                }
            }
            Kind::ImportDeclaration => {
                if let Some(c) = s.as_import_declaration().import_clause() {
                    add(c);
                    if let Some(b) = c.as_import_clause().named_bindings() {
                        if b.kind() == Kind::NamedImports {
                            for &e in b.elements() { add(e); }
                        } else {
                            add(b);
                        }
                    }
                }
            }
            _ => add(s),
        }
    }
    names
}

fn annotation(file: P<SourceFile>, names: &Bindings, node: P<Node>, result: bool, label: &str) -> Result<Ty, String> {
    let Some(t) = node.type_node() else {
        return Err(error(file, node, &format!("{label} needs an explicit type annotation")));
    };
    let unsupported = || error(file, t, &format!("unsupported type for {label}. Use number, boolean, TsnHandle, a string or numeric typed array parameter, or a void result"));
    let reference = match t.kind() {
        Kind::NumberKeyword => return Ok(Ty::Number),
        Kind::BooleanKeyword => return Ok(Ty::Boolean),
        Kind::StringKeyword if !result => return Ok(Ty::String),
        Kind::VoidKeyword if result => return Ok(Ty::Void),
        Kind::TypeReference => t.as_type_reference_node(),
        _ => return Err(unsupported()),
    };
    let id = reference.type_name();
    if id.kind() != Kind::Identifier || reference.type_arguments().is_some() {
        return Err(unsupported());
    }
    let name = id.text();
    if name == "TsnHandle" {
        if let Some(Some(alias)) = names.get(name)
            && alias.kind() == Kind::TypeAliasDeclaration
            && alias.type_parameter_list().is_none()
            && alias.type_node().is_some_and(|t| t.kind() == Kind::NumberKeyword)
        {
            return Ok(Ty::Handle);
        }
        return Err(error(file, id, "TsnHandle requires exactly one local declaration 'type TsnHandle = number'"));
    }
    let (_, view) = VIEWS.iter().copied().find(|&(n, _)| n == name).ok_or_else(unsupported)?;
    if result {
        return Err(error(file, id, &format!("typed array result is unsupported for {label}")));
    }
    if names.contains_key(name) {
        return Err(error(file, id, &format!("local binding shadows the built-in type {name}")));
    }
    Ok(view)
}

fn reserved(name: &str) -> bool {
    crate::globals::is_global(name) || crate::nodelib::GLOBALS.iter().any(|g| g.0 == name)
        || matches!(name, "arguments" | "eval" | "require" | "module" | "exports" | "constructor" | "prototype"
            | "toString" | "toLocaleString" | "valueOf" | "hasOwnProperty" | "isPrototypeOf" | "propertyIsEnumerable")
}

fn signature(file: P<SourceFile>, names: &Bindings, s: P<Node>, host: bool) -> Result<Signature, String> {
    let f = s.as_function_declaration();
    let Some(id) = f.name().filter(|n| n.kind() == Kind::Identifier) else {
        return Err(error(file, s, "expected a named function"));
    };
    let name = id.text();
    if !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || name.len() > 80 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(error(file, id, &format!("invalid ABI name '{name}'. Use an ASCII letter followed by ASCII letters, digits or underscores, at most 80 characters total")));
    }
    if names.get(name) != Some(&Some(s)) {
        return Err(error(file, id, &format!("duplicate binding or overload for '{name}'")));
    }
    if host && reserved(name) {
        return Err(error(file, id, &format!("host callback '{name}' conflicts with a reserved global")));
    }
    if f.type_parameters().is_some() || f.asterisk_token().is_some() || f.modifiers().is_none_or(|m| m.nodes().len() != 1) {
        return Err(error(file, s, &format!("'{name}' must be a synchronous, non-generic function without decorators or extra modifiers")));
    }
    if host == f.body().is_some() {
        return Err(error(file, s, "exported functions need a body, declared callbacks must have none. Overloads are unsupported"));
    }
    let mut params = Vec::new();
    let mut seen = FxHashSet::default();
    for &p in s.parameters() {
        let arg = p.as_parameter_declaration();
        let key = arg.name();
        if key.kind() != Kind::Identifier || key.text() == "this" || arg.modifiers().is_some()
            || arg.question_token().is_some() || arg.dot_dot_dot_token().is_some() || arg.initializer().is_some()
        {
            return Err(error(file, p, &format!("'{name}' requires simple named parameters without this, modifiers, destructuring, optional, rest or default values")));
        }
        if !seen.insert(key.text()) {
            return Err(error(file, key, &format!("duplicate parameter '{}' in '{name}'", key.text())));
        }
        params.push(annotation(file, names, p, false, &format!("parameter '{}' of '{name}'", key.text()))?);
    }
    let result = annotation(file, names, s, true, &format!("return of '{name}'"))?;
    Ok(Signature { name: name.into(), params, result })
}

pub fn parse(file: P<SourceFile>) -> Result<Api, String> {
    if !crate::npm::is_ts_name(file.file_name()) || file.is_declaration_file() {
        return Err(error(file, file.as_node(), "expected a TypeScript implementation entry"));
    }
    if let Some(d) = file.diagnostics().first() {
        let (line, col) = crate::hir::line_col(file.text(), d.pos().unwrap_or(0) as usize);
        return Err(format!("{}:{line}:{col}: embedding ABI: TS{} {}", file.file_name(), d.code(), d.message_text()));
    }
    let names = bindings(file);
    let mut api = Api::default();
    for &s in file.as_node().statements() {
        let has = |k| s.modifiers().is_some_and(|m| m.nodes().iter().any(|n| n.kind() == k));
        if has(Kind::DefaultKeyword) || s.kind() == Kind::ExportAssignment {
            return Err(error(file, s, "default exports and export assignments are unsupported"));
        }
        if matches!(s.kind(), Kind::TypeAliasDeclaration | Kind::InterfaceDeclaration) {
            continue;
        }
        if s.kind() == Kind::ExportDeclaration {
            if s.is_type_only() || s.as_export_declaration().export_clause.is_some_and(|c|
                c.kind() == Kind::NamedExports && c.elements().iter().all(|n| n.is_type_only()))
            {
                continue;
            }
            return Err(error(file, s, "use a direct named 'export function' instead of an export list or re-export"));
        }
        let (export, host) = (has(Kind::ExportKeyword), has(Kind::DeclareKeyword));
        if !export && !host { continue; }
        if s.kind() != Kind::FunctionDeclaration || (export && host) {
            return Err(error(file, s, "expected 'export function' with a body or a private 'declare function' callback"));
        }
        let sig = signature(file, &names, s, host)?;
        if host { api.imports.push(sig); } else { api.exports.push(sig); }
    }
    if api.exports.is_empty() {
        return Err(error(file, file.as_node(), "expected at least one named 'export function'"));
    }
    Ok(api)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(source: &str) -> Result<Api, String> {
        let options = tsrs_ast::SourceFileParseOptions {
            file_name: "/abi.ts".into(),
            path: tsrs_core::tspath::Path::new("/abi.ts"),
            external_module_indicator_options: Default::default(),
        };
        parse(tsrs_parser::parse_source_file(options, source, tsrs_core::ScriptKind::TS))
    }

    #[test]
    fn signatures_follow_source_order_and_skip_private_helpers() {
        use Ty::*;
        let api = entry(r#"
            function $本地(x: string) { return x; }
            declare function host_1(id: TsnHandle, value: boolean): void;
            export function tick($时间: number, flag: boolean): TsnHandle { return 1; }
            export type TsnHandle = number;
            declare function sample(name: string, p: Float32Array): number;
            export function submit(a: Uint8Array, b: Uint8ClampedArray, c: Int8Array,
                d: Uint16Array, e: Int16Array, f: Uint32Array, g: Int32Array,
                h: Float32Array, i: Float64Array): boolean { return true; }
            export function end(reason: string): void {}
        "#).unwrap();
        assert_eq!(api.exports.len(), 3);
        assert_eq!(api.imports.len(), 2);
        assert_eq!(api.exports[0], Signature { name: "tick".into(), params: vec![Number, Boolean], result: Handle });
        assert_eq!(api.exports[1], Signature { name: "submit".into(), params: vec![U8, U8Clamped, I8, U16, I16, U32, I32, F32, F64], result: Boolean });
        assert_eq!(api.exports[2], Signature { name: "end".into(), params: vec![String], result: Void });
        assert_eq!(api.imports[0], Signature { name: "host_1".into(), params: vec![Handle, Boolean], result: Void });
        assert_eq!(api.imports[1], Signature { name: "sample".into(), params: vec![String, F32], result: Number });
    }

    #[test]
    fn signatures_reject_unrepresentable_exports_and_callbacks() {
        for invalid in [
            "export default function f(): void {}",
            "export async function f(): Promise<void> {}",
            "export function* f(): void {}",
            "export function f<T>(): void {}",
            "export function f(x: number): void; export function f(x: number): void {}",
            "export function f() {}",
            "export function f(x): void {}",
            "export function f(x?: number): void {}",
            "export function f(...x: number[]): void {}",
            "export function f(x: number = 1): void {}",
            "export function f({x}: number): void {}",
            "export function f(this: number): void {}",
            "export function f(x: number, x: number): void {}",
            "export function f(x: BigInt64Array): void {}",
            "export function f(x: Uint8Array<ArrayBuffer>): void {}",
            "export function f(x: number | boolean): void {}",
            "export function f(x: void): void {}",
            "export function f(): Float32Array { throw 1; }",
            "export const f = (): void => {};",
            "export { f } from './other';",
            "declare function h(x: number): Uint8Array;",
            "declare function h(): string;",
            "export function f(): string { return ''; }",
            "declare function h(x: String): void;",
            "declare function h(): void; declare function h(): void;",
            "declare function h(): void; function h(): void {}",
            "export declare function h(): void;",
            "type TsnHandle = string; declare function h(x: TsnHandle): void;",
            "type TsnHandle<T> = number; declare function h(x: TsnHandle): void;",
            "declare function h(x: TsnHandle): void;",
            "type Uint8Array = string; declare function h(x: Uint8Array): void;",
            "import type { Other as Uint8Array } from './types'; declare function h(x: Uint8Array): void;",
            "declare function h(): void; const { h } = o;",
            "declare function process(): void;",
            "declare function setTimeout(): void;",
            "declare function constructor(): void;",
        ] {
            let err = entry(&format!("export function valid(): void {{}}\n{invalid}")).unwrap_err();
            assert!(err.starts_with("/abi.ts:2:"), "{invalid}: {err}");
        }
        assert!(entry("declare function h(): void;").is_err());
    }

    #[test]
    fn abi_names_are_bounded_ascii_identifiers() {
        let max = "x".repeat(80);
        assert!(entry(&format!("export function {max}(): void {{}}")).is_ok());
        let long = format!("{max}x");
        for name in ["_f", "h$", "无", &long] {
            for source in [format!("export function {name}(): void {{}}"),
                format!("declare function {name}(): void; export function f(): void {{}}")]
            {
                let err = entry(&source).unwrap_err();
                assert!(err.contains("ASCII"), "{source}: {err}");
            }
        }
    }
}
