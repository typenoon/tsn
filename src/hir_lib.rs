//! Free names of the global object (docs/design-v2-ir.md §8.5): a free identifier is [[Get]] on the global object at run time
//! (`EK::Global`, a ReferenceError there when the property is missing). `typeof X` of a free name must not throw: it reads X
//! as a property of globalThis (undefined when missing), so feature probes (`typeof document`, `typeof WebAssembly`) work.
use super::*;

impl<'c> Lower<'c> {
    /// `typeof X` where X is a free identifier: `typeof globalThis.X`.
    pub(super) fn typeof_free_name(&mut self, e: P<Node>) -> Res<Option<HExpr>> {
        let mut e = e;
        while e.kind() == Kind::ParenthesizedExpression {
            e = e.expression().unwrap();
        }
        if e.kind() != Kind::Identifier || matches!(e.text(), "undefined" | "NaN" | "Infinity" | "globalThis") {
            return Ok(None);
        }
        if let Some(f) = self.vm_free(e) {
            return Ok(Some(HExpr { k: self.vm_typeof(e, f), ty: HTy::Other })); // a name of a node:vm script's context
        }
        if self.is_cjs_require(e) || self.is_cjs_wrapper_name(e) {
            return Ok(None); // the CommonJS wrapper's function, its `module` / `exports` / `__filename` / `__dirname`
        }
        // free: no symbol at all (an undeclared name), or only declarations that describe a global (declaration files,
        // `declare` in the program); the globals lib modules implement (process, Buffer, URL, ...) are not
        if let Some(sym) = self.c.get_symbol_at_location_exported(e) {
            let ds = sym.declarations();
            let global_only = !ds.is_empty()
                && ds.iter().all(|&d| ambient_value_decl(d) || tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.is_declaration_file()));
            if !global_only || (crate::nodelib::GLOBALS.iter().any(|g| g.0 == e.text()) && !self.node.replaced.contains(e.text())) {
                return Ok(None);
            }
        }
        if let Some(k) = self.defined(e)? {
            return Ok(Some(HExpr { k, ty: HTy::Other }));
        }
        let g = HExpr { k: EK::Global("globalThis".to_string()), ty: HTy::Other };
        Ok(Some(HExpr { k: EK::Get(Box::new(g), Key::Name(e.text().to_string())), ty: HTy::Other }))
    }
}

/// A declaration that only describes a value living elsewhere (`declare const X`, `declare function f()`, `declare class C`,
/// members of `declare global`): reads of it are reads of the global object. `__tsn2_` natives (lib) are not globals.
pub(super) fn ambient_value_decl(d: P<Node>) -> bool {
    use tsrs_ast::ModifierFlags;
    let ambient = d.flags().intersects(tsrs_ast::NodeFlags::Ambient) || tsrs_ast::has_syntactic_modifier(d, ModifierFlags::Ambient);
    if !ambient {
        return false;
    }
    if d.name().is_some_and(|n| n.kind() == Kind::Identifier && n.text().starts_with("__tsn2_")) {
        return false;
    }
    match d.kind() {
        Kind::VariableDeclaration | Kind::ClassDeclaration | Kind::ModuleDeclaration | Kind::EnumDeclaration => true,
        Kind::FunctionDeclaration => d.body().is_none(),
        _ => false,
    }
}
