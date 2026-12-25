//! A small, typed C ABI. Never expose a tagged JS value or a GC address as
//! a persistent host handle. Calls always use the generic JS entry stub.
use crate::embed_sig::{Api, Signature, Ty};
use crate::hir::{self, Callee, EK, HExpr, HStmt, HTy};
use std::fmt::Write;
use tsrs_ast::{Kind, SourceFile};
use tsrs_core::P;

pub const CAPTURE: &str = "__tsn2_embed_capture";
pub const HEADER: &str = "TSN_INTERNAL_STATICLIB";

pub fn is_entry(path: &str) -> bool {
    (path.ends_with(".ts") || path.ends_with(".mts")) && !path.ends_with(".d.ts") && !path.ends_with(".d.mts")
}

// Never allow a check or an inherited environment variable to select an
// arbitrary header path. Only the driver child receives this private switch.
pub fn header_path(check: bool) -> Option<std::path::PathBuf> {
    if check || std::env::var_os(HEADER)?.as_os_str() != "1" || std::env::var_os("TSN_TELEMETRY_CHILD")?.as_os_str() != "1" {
        return None;
    }
    let out = std::path::PathBuf::from(std::env::var_os("TSN_OUT")?);
    (out.file_name()? == "out.c").then(|| out.with_extension("h"))
}

impl Ty {
    fn view(self) -> Option<(&'static str, &'static str)> {
        use Ty::*;
        Some(match self {
            U8 => ("uint8_t", "TSN2_EK_U8"),
            U8Clamped => ("uint8_t", "TSN2_EK_U8C"),
            I8 => ("int8_t", "TSN2_EK_I8"),
            U16 => ("uint16_t", "TSN2_EK_U16"),
            I16 => ("int16_t", "TSN2_EK_I16"),
            U32 => ("uint32_t", "TSN2_EK_U32"),
            I32 => ("int32_t", "TSN2_EK_I32"),
            F32 => ("float", "TSN2_EK_F32"),
            F64 => ("double", "TSN2_EK_F64"),
            _ => return None,
        })
    }

    fn scalar(self) -> &'static str {
        match self {
            Ty::Number => "double",
            Ty::Boolean => "uint8_t",
            Ty::Handle => "uint32_t",
            _ => unreachable!(),
        }
    }

    fn boxed(self, v: &str) -> String {
        match self {
            Ty::Number | Ty::Handle => format!("tsn2_num((double){v})"),
            Ty::Boolean => format!("tsn2_bool({v})"),
            Ty::Void => "TSN2_UNDEF".into(),
            _ => unreachable!(),
        }
    }

    // Check the actual JS value, even for an annotated return or a callback
    // called through an untyped alias. In particular never cast a NaN to u32.
    fn extract(self, v: &str) -> (String, String) {
        match self {
            Ty::Number => (format!("tsn2_isnum({v})"), format!("tsn2_d({v})")),
            Ty::Boolean => (format!("tsn2_isbool({v})"), format!("({v} == TSN2_TRUE)")),
            Ty::Handle => (format!("tsn2_embed_handle({v})"), format!("(uint32_t)tsn2_d({v})")),
            _ => unreachable!(),
        }
    }
}

impl Signature {
    fn args(&self, host: bool) -> String {
        let mut args = Vec::new();
        if host {
            args.push("void *userdata".to_string());
        }
        for (i, &ty) in self.params.iter().enumerate() {
            if ty == Ty::String {
                args.push(format!("const uint8_t *a{i}, size_t n{i} /* UTF-8 bytes */"));
            } else if let Some((t, _)) = ty.view() {
                args.push(format!("const {t} *a{i}, size_t n{i}"));
            } else {
                args.push(format!("{} a{i}", ty.scalar()));
            }
        }
        if self.result != Ty::Void {
            args.push(format!("{} *out", self.result.scalar()));
        }
        if args.is_empty() { "void".into() } else { args.join(", ") }
    }

    fn host_callback(&self, o: &mut String) {
        let name = &self.name;
        let _ = writeln!(o, "TSN2_NATIVE(tsn2_bridge_cb_{name}) {{");
        let mut args = vec!["tsn2_host_api.userdata".to_string()];
        let mut strings = Vec::new();
        let _ = writeln!(o, "  if (argc != {}) goto invalid;", self.params.len());
        for (i, &ty) in self.params.iter().enumerate() {
            let v = format!("argv[{i}]");
            if ty == Ty::String {
                let _ = writeln!(o, "  if (!tsn2_isstr({v})) goto invalid;");
                strings.push(i);
                args.push(format!("text{i}.p, text{i}.n"));
            } else if let Some((t, ek)) = ty.view() {
                let _ = writeln!(o, "  if (!tsn2_embed_view_ok({v}, {ek})) goto invalid;");
                // No further JS execution between validation and the callback.
                args.push(format!("(const {t} *)tsn2_ta_ptr(tsn2_ta({v})), tsn2_ta({v})->len"));
            } else {
                let (test, value) = ty.extract(&v);
                let _ = writeln!(o, "  if (!({test})) goto invalid;");
                args.push(value);
            }
        }
        if self.result != Ty::Void {
            let _ = writeln!(o, "  {} result = 0;", self.result.scalar());
            args.push("&result".into());
        }
        let call = format!("tsn2_host_api.host_{name}({})", args.join(", "));
        if strings.is_empty() {
            let _ = writeln!(o, "  if ({call} != 0) {{");
        } else {
            // Flattening a rope can collect and detach other slices. Root all
            // arguments and finish every flatten before borrowing any pointer.
            o.push_str("  int status;\n  {\n    TSN2_TMP_ROOTS(argv, argc);\n");
            for i in &strings {
                let _ = writeln!(o, "    tsn2_flat_or_part(tsn2_s(argv[{i}]));");
            }
            for i in &strings {
                let _ = writeln!(o, "    TsnEmbedText2 text{i} = tsn2_embed_utf8(argv[{i}]);");
            }
            let _ = writeln!(o, "    status = {call};");
            for i in &strings {
                let _ = writeln!(o, "    free(text{i}.owned);");
            }
            o.push_str("  }\n  if (status != 0) {\n");
        }
        let _ = writeln!(o, "    tsn2_raise(TSN2_E_TYPE, \"host callback {name} failed\"); return TSN2_UNDEF;\n  }}");
        if self.result == Ty::Boolean {
            o.push_str("  if (result > 1) goto invalid;\n");
        }
        let _ = writeln!(o, "  return {};\ninvalid:\n  tsn2_raise(TSN2_E_TYPE, \"invalid host call: {name}\"); return TSN2_UNDEF;\n}}", self.result.boxed("result"));
    }

    fn export(&self, o: &mut String, index: usize) {
        let name = &self.name;
        let _ = writeln!(o, "int tsn_export_{name}({}) {{", self.args(false));
        o.push_str("  if (!tsn2_embed_enter(__builtin_frame_address(0), false)) return tsn2_embed_reject(TSN_ERR_STATE, \"runtime unavailable on this thread or in this state\");\n");
        if self.result != Ty::Void {
            o.push_str("  if (!out) return tsn2_embed_fail(TSN_ERR_ARGUMENT, \"null result pointer\", false);\n");
        }
        let n = self.params.len();
        let _ = writeln!(o, "  TsnV args[{}] = {{0}};\n  TSN2_TMP_ROOTS(args, {n});", n.max(1));
        for (i, &ty) in self.params.iter().enumerate() {
            if ty == Ty::String {
                let _ = writeln!(o, "  if (!tsn2_embed_decode(a{i}, n{i}, &args[{i}])) return tsn2_embed_fail(TSN_ERR_ARGUMENT, \"invalid UTF-8 string\", false);");
            } else if let Some((_, ek)) = ty.view() {
                let _ = writeln!(o, "  if ((!a{i} && n{i}) || n{i} >= TSN2_BYTES_MAX / sizeof(*a{i})) return tsn2_embed_fail(TSN_ERR_ARGUMENT, \"invalid typed array\", false);");
                let _ = writeln!(o, "  args[{i}] = tsn2_embed_copy(a{i}, n{i}, {ek});");
                o.push_str("  if (tsn2_pend) return tsn2_embed_exception(false);\n");
            } else {
                if ty == Ty::Boolean {
                    let _ = writeln!(o, "  if (a{i} > 1) return tsn2_embed_fail(TSN_ERR_ARGUMENT, \"invalid boolean\", false);");
                }
                let _ = writeln!(o, "  args[{i}] = {};", ty.boxed(&format!("a{i}")));
            }
        }
        let _ = writeln!(o, "  TsnV r = tsn2_call(tsn2_exports[{index}], TSN2_UNDEF, {n}, args);");
        o.push_str("  if (tsn2_pend) return tsn2_embed_exception(false);\n");
        if self.result != Ty::Void {
            let (test, value) = self.result.extract("r");
            let _ = writeln!(o, "  if (!({test})) return tsn2_embed_fail(TSN_ERR_RESULT, \"invalid result: {name}\", false);\n  *out = {value};");
        } else {
            o.push_str("  (void)r;\n");
        }
        o.push_str("  return tsn2_embed_done(false);\n}\n");
    }
}

impl Api {
    pub fn needs_views(&self) -> bool {
        self.exports.iter().chain(&self.imports).any(|s| s.params.iter().any(|t| t.view().is_some()))
    }

    /// Keep each function object reachable and give prediction the calls
    /// its C wrapper can make, keyed by the very same declaration.
    pub fn capture(&self, file: P<SourceFile>, modules: &mut [hir::Module]) -> Result<Vec<(hir::DeclId, Vec<Ty>)>, String> {
        let mut exports = Vec::new();
        let m = modules.iter_mut().find(|m| m.path == file.file_name()).ok_or("missing embedding entry")?;
        let expr = |k| HExpr { k, ty: HTy::Other };
        for (i, sig) in self.exports.iter().enumerate() {
            let stmt = file.as_node().statements().iter().copied().find(|s|
                s.kind() == Kind::FunctionDeclaration && s.body().is_some() && s.name().is_some_and(|n| n.text() == sig.name)
            ).ok_or_else(|| format!("missing definition for {}", sig.name))?;
            let id = hir::decl_id(file.file_name(), stmt);
            if !m.funcs.iter().any(|f| f.id == id) {
                return Err(format!("--staticlib requires a fixed function binding for {}", sig.name));
            }
            let args = vec![expr(EK::Num(i as f64)), expr(EK::FuncRef(id))];
            m.init.push(HStmt::Expr(expr(EK::Call(Callee::Native(CAPTURE.into(), 2), args))));
            exports.push((id, sig.params.clone()));
        }
        Ok(exports)
    }

    pub fn header(&self) -> String {
        let mut o = String::from(r#"/* Generated by tsn build --staticlib. */
#ifndef TSN_EMBED_API_H
#define TSN_EMBED_API_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* One runtime per process. Call from the initializing thread, without re-entry.
 * Array lengths are element counts. Export arguments are copied; callback
 * views are read-only borrows valid only until the callback returns.
 * Strings are length-delimited UTF-8 and can contain NUL. Export inputs
 * require valid UTF-8 (at most 536870888 bytes). Callback strings replace
 * unpaired surrogates with U+FFFD and are borrowed like array views.
 * Callbacks return zero on success and write any scalar result to *out. */
enum { TSN_OK = 0, TSN_ERR_STATE = 1, TSN_ERR_ARGUMENT = 2,
       TSN_ERR_EXCEPTION = 3, TSN_ERR_RESULT = 4 };
typedef struct tsn_host {
    void *userdata;
"#);
        for sig in &self.imports {
            let _ = writeln!(o, "    int (*host_{})({});", sig.name, sig.args(true));
        }
        o.push_str(r#"} tsn_host;
#if defined(__GNUC__)
#pragma GCC visibility push(default)
#endif
int tsn_embed_init(const tsn_host *host);
int tsn_embed_step(int *pending);
int tsn_embed_close(void);
const char *tsn_embed_last_error(void);
"#);
        for sig in &self.exports {
            let _ = writeln!(o, "int tsn_export_{}({});", sig.name, sig.args(false));
        }
        o.push_str("#if defined(__GNUC__)\n#pragma GCC visibility pop\n#endif\n#ifdef __cplusplus\n}\n#endif\n#endif\n");
        o
    }

    pub fn bindings(&self, o: &mut String) {
        o.push_str(&self.header());
        let _ = writeln!(o, "#define TSN2_EXPORT_COUNT {}", self.exports.len());
        if self.needs_views() {
            o.push_str("#define TSN2_EMBED_VIEWS 1\n");
        }
        o.push_str("#include \"tsn2_embed_abi.h\"\n");
        for sig in &self.imports {
            sig.host_callback(o);
        }
        for (i, sig) in self.exports.iter().enumerate() {
            sig.export(o, i);
        }
    }

    pub fn begin(&self, o: &mut String) {
        o.push_str("int tsn_embed_init(const tsn_host *host) {\n");
        if !self.imports.is_empty() {
            o.push_str("  if (!host) return tsn2_embed_reject(TSN_ERR_ARGUMENT, \"missing host callback\");\n");
        }
        for sig in &self.imports {
            let _ = writeln!(o, "  if (!host->host_{}) return tsn2_embed_reject(TSN_ERR_ARGUMENT, \"missing host callback\");", sig.name);
        }
        o.push_str("  if (!tsn2_embed_enter(__builtin_frame_address(0), true)) return tsn2_embed_reject(TSN_ERR_STATE, \"runtime unavailable on this thread or in this state\");\n");
        o.push_str("  if (host) tsn2_host_api = *host;\n");
    }

    pub fn register(&self, o: &mut String) {
        o.push_str("  for (size_t i = 0; i < TSN2_EXPORT_COUNT; ++i) tsn2_gc_root(&tsn2_exports[i]);\n");
        for sig in &self.imports {
            let n = &sig.name;
            let _ = writeln!(o, "  if (tsn2_has(tsn2_ov(tsn2_global), tsn2_cs(\"{n}\"))) return tsn2_embed_fail(TSN_ERR_ARGUMENT, \"global already defined: {n}\", true);");
            let _ = writeln!(o, "  tsn2_defv(tsn2_global, \"{n}\", tsn2_native(\"{n}\", tsn2_bridge_cb_{n}), TSN2_A_NOENUM);");
            o.push_str("  if (tsn2_pend) return tsn2_embed_exception(true);\n");
        }
    }
}
