use rustc_hash::FxHashMap;
use std::io::{Error, Result};
use std::rc::Rc;
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_checker::Checker;
use tsrs_compiler::{Context, Program};
use tsrs_core::P;

use crate::{npm, resolve};

const NONE: u32 = u32::MAX;
const MAGIC: u32 = u32::from_le_bytes(*b"TSNS");
const VERSION: u32 = 1;

// The numeric kind domain is part of the v1 wire contract.
const _: () = {
    assert!(Kind::StringLiteral as u32 == 10);
    assert!(Kind::NoSubstitutionTemplateLiteral as u32 == 14);
    assert!(Kind::Identifier as u32 == 79);
    assert!(Kind::ExportKeyword as u32 == 94);
    assert!(Kind::ImportDeclaration as u32 == 274);
    assert!(Kind::ExportAssignment as u32 == 279);
    assert!(Kind::ExportDeclaration as u32 == 280);
    assert!(Kind::SourceFile as u32 == 308);
    assert!(Kind::Count as u32 == 352);
};

// Reserve the all-ones sentinel even on 64-bit hosts.
fn index(n: usize) -> Result<u32> {
    if n >= NONE as usize {
        return Err(Error::other("snapshot exceeds v1 size limit"));
    }
    Ok(n as u32)
}

#[derive(Default)]
pub struct Snapshot {
    files: Vec<[u32; 6]>,
    nodes: Vec<[u32; 9]>,
    specs: Vec<[u32; 4]>,
    diagnostics: Vec<[u32; 6]>,
    types: Vec<[u32; 1]>,
    symbols: u32,
    strings: Vec<Rc<str>>,
    ids: FxHashMap<Rc<str>, u32>,
}

impl Snapshot {
    fn intern(&mut self, s: &str) -> Result<u32> {
        if let Some(&id) = self.ids.get(s) {
            return Ok(id);
        }
        let id = index(self.strings.len())?;
        let text = Rc::<str>::from(s);
        self.strings.push(Rc::clone(&text));
        self.ids.insert(text, id);
        Ok(id)
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let header = [
            MAGIC,
            VERSION,
            0,
            index(self.files.len())?,
            index(self.nodes.len())?,
            index(self.specs.len())?,
            index(self.diagnostics.len())?,
            index(self.types.len())?,
            self.symbols,
            index(self.strings.len())?,
        ];
        let words = header.len()
            + self.files.len() * 6
            + self.nodes.len() * 9
            + self.specs.len() * 4
            + self.diagnostics.len() * 6
            + self.types.len()
            + self.strings.len()
            + 1;
        let size = index(words * 4 + self.strings.iter().map(|s| s.len()).sum::<usize>())?;
        let mut bytes = Vec::with_capacity(size as usize);
        for word in header
            .iter()
            .chain(self.files.as_flattened())
            .chain(self.nodes.as_flattened())
            .chain(self.specs.as_flattened())
            .chain(self.diagnostics.as_flattened())
            .chain(self.types.as_flattened())
        {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let mut offset = 0;
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for s in &self.strings {
            offset += s.len();
            bytes.extend_from_slice(&index(offset)?.to_le_bytes());
        }
        for s in &self.strings {
            bytes.extend_from_slice(s.as_bytes());
        }
        debug_assert_eq!(size as usize, bytes.len());
        bytes[8..12].copy_from_slice(&size.to_le_bytes());
        Ok(bytes)
    }

    // Test oracle from the original in-memory rows, independent of the wire layout.
    #[allow(dead_code)] // Used by examples/snapshot.
    pub fn dump(&self) {
        println!("symbols {}", self.symbols);
        for f in &self.files {
            println!("file {f:?}");
        }
        for n in &self.nodes {
            println!("node {n:?}");
        }
        for s in &self.specs {
            println!("spec {s:?}");
        }
        for d in &self.diagnostics {
            println!("diag {d:?}");
        }
        for t in &self.types {
            println!("type {t:?}");
        }
        for s in &self.strings {
            println!("string {s}");
        }
    }
}

// Malformed attributes can have arbitrary expression values. Node::text() panics
// on most such nodes, and the snapshot must still include their diagnostics.
pub(crate) fn attributes(decl: P<Node>) -> u32 {
    let list = match decl.kind() {
        Kind::ImportDeclaration => decl.as_import_declaration().attributes(),
        Kind::ExportDeclaration => decl.as_export_declaration().attributes(),
        _ => None,
    };
    let Some(list) = list else { return 0 };
    let mut flags = 0;
    for item in list.as_import_attributes().attributes().nodes() {
        let attr = item.as_import_attribute();
        if attr
            .name
            .is_some_and(|n| matches!(n.kind(), Kind::Identifier | Kind::StringLiteral) && n.text() == "type")
            && attr.value.kind() == Kind::StringLiteral
        {
            flags |= match attr.value.text() {
                "json" => 1,
                "text" => 2,
                _ => 0,
            };
        }
    }
    flags
}

pub(crate) fn site_flags(spec: P<Node>, kind: u32, probe: bool) -> u32 {
    let attrs = spec.parent().map_or(0, attributes);
    if probe && kind < 2 && resolve::is_package_subpath(spec.text()) { attrs | 4 } else { attrs }
}

pub fn checker_source(checker: &mut Checker, spec: P<Node>) -> Option<Option<P<SourceFile>>> {
    let symbol = checker.resolve_external_module_name_exported(spec, None)?;
    Some(symbol.declarations().iter().copied().find(|d| d.kind() == Kind::SourceFile).map(|d| d.as_source_file_p()))
}

pub fn literal_sites(checker: &mut Checker, f: P<SourceFile>) -> impl Iterator<Item = (P<Node>, resolve::Kind, u32)> + use<> {
    let mut sites = npm::specifiers(f);
    // .cts keeps TypeScript initialization. Its supported require calls are
    // collected separately from JS specifiers (see npm and hir_cjs::cjs_call).
    npm::cts_requires(checker, f, |spec| {
        let text = spec.text();
        if crate::nodelib::builtin_name(text).is_some() || (resolve::is_path_spec(text) && text.ends_with(".json")) {
            sites.push((spec, resolve::Kind::Require));
        }
    });
    sites.into_iter().filter_map(|(spec, loader)| {
        // Parser recovery can yield a missing or non-literal module expression.
        if !matches!(spec.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral) {
            return None;
        }
        let kind = match (loader, spec.parent().map(|p| p.kind())) {
            (resolve::Kind::Require, _) => 3,
            (_, Some(Kind::ImportDeclaration)) => 0,
            (_, Some(Kind::ExportDeclaration)) => 1,
            _ => 2,
        };
        Some((spec, loader, kind))
    })
}

pub fn collect(program: &'static Program, checker: &mut Checker) -> Result<Snapshot> {
    let mut out = Snapshot::default();
    let ctx = Context::default();
    let mut files: Vec<_> = program
        .source_files()
        .iter()
        .copied()
        .filter(|f| !f.is_declaration_file() && !program.is_source_file_default_library(f.path()))
        .collect();
    files.sort_by(|a, b| a.file_name().cmp(b.file_name()));
    let mut by_name = FxHashMap::default();
    for (i, f) in files.iter().enumerate() {
        by_name.insert(f.file_name(), index(i)?);
    }

    let mut types = FxHashMap::default();
    let mut symbols = FxHashMap::default();
    for &f in &files {
        let file = by_name[f.file_name()];
        let path = out.intern(f.file_name())?;
        let source = out.intern(f.text())?;
        let mut diagnostics = program.get_syntactic_diagnostics(&ctx, Some(f));
        diagnostics.extend(program.get_semantic_diagnostics_with_checker(&ctx, checker, f));
        for d in diagnostics {
            let at = d
                .file()
                .and_then(|sf| by_name.get(sf.file_name()).copied())
                .unwrap_or(NONE);
            let message = out.intern(&d.localize())?;
            out.diagnostics.push([
                at,
                d.pos().unwrap_or(NONE),
                d.end().unwrap_or(NONE),
                d.category() as u32,
                d.code() as u32,
                message,
            ]);
        }

        // Breadth-first numbering makes each immediate child list a contiguous range.
        // Addresses are used only for lookups, never for ordering or serialized IDs.
        let root = index(out.nodes.len())?;
        let mut queue = vec![f.as_node()];
        let mut nodes = FxHashMap::default();
        let mut i = 0;
        while i < queue.len() {
            let n: P<Node> = queue[i];
            let id = index(out.nodes.len())?;
            if nodes.insert(n, id).is_some() {
                return Err(Error::other("tsrs returned a shared AST node"));
            }
            let first = index(root as usize + queue.len())?;
            let before = queue.len();
            n.for_each_child(&mut |c| {
                queue.push(c);
                false
            });
            let text = match n.kind() {
                Kind::Identifier
                | Kind::PrivateIdentifier
                | Kind::StringLiteral
                | Kind::NoSubstitutionTemplateLiteral
                | Kind::NumericLiteral
                | Kind::BigIntLiteral
                | Kind::RegularExpressionLiteral
                | Kind::TemplateHead
                | Kind::TemplateMiddle
                | Kind::TemplateTail => out.intern(n.text())?,
                _ => NONE,
            };
            let mut ty = NONE;
            let mut symbol = NONE;
            if n.kind() == Kind::Identifier {
                let t = checker.get_type_at_location(n);
                if let Some(&existing) = types.get(&t) {
                    ty = existing;
                } else {
                    ty = index(types.len())?;
                    types.insert(t, ty);
                    let label = out.intern(&checker.type_to_string_exported(t))?;
                    out.types.push([label]);
                }
                if let Some(s) = checker.get_symbol_at_location_exported(n) {
                    let next = index(symbols.len())?;
                    symbol = *symbols.entry(s).or_insert(next);
                }
            }
            out.nodes.push([
                file,
                n.kind() as u32,
                n.loc().source_pos().unwrap_or(NONE),
                n.loc().source_end().unwrap_or(NONE),
                first,
                index(queue.len() - before)?,
                text,
                ty,
                symbol,
            ]);
            i += 1;
        }

        let start = index(out.specs.len())?;
        let probe = npm::ts_subpaths(program, f);
        for (spec, _, kind) in literal_sites(checker, f) {
            let attrs = site_flags(spec, kind, probe);
            let target = checker_source(checker, spec)
                .flatten()
                .and_then(|source| by_name.get(source.file_name()).copied())
                .unwrap_or(NONE);
            let id = *nodes
                .get(&spec)
                .ok_or_else(|| Error::other("specifier absent from AST"))?;
            out.specs.push([id, kind, attrs, target]);
        }
        out.files.push([
            path,
            source,
            root,
            index(queue.len())?,
            start,
            index(out.specs.len())? - start,
        ]);
    }
    out.symbols = index(symbols.len())?;
    Ok(out)
}
