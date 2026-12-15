//! Node's built-in modules in v2 (docs/REPORT-v2node.md): `"fs"` / `"node:fs"` / `"fs/promises"` are ordinary TypeScript
//! modules under lib/node/ (`fs.ts`, `fs/promises.ts`), compiled with the user program through HIR → MIR → LIR.
//! - Type checking of user code still uses @types/node; the implementation is linked by export name: an import binding
//!   whose module specifier names a built-in module resolves to the same-named export of the implementation module
//!   (never through the checker's symbol for the @types/node declaration).
//! - A built-in module without an implementation file, or a name the implementation does not export: compile-time error.
//! - Native functions: `declare function __tsn2_xxx(...)` in a lib file; a call is a direct C call of `__tsn2_xxx`
//!   (rt/tsn2_node.h), every argument and the result a TsnV.
use rustc_hash::FxHashMap;
use tsrs_ast::{Kind, Node, SourceFile};
use tsrs_core::P;

/// Node's built-in module names (without `node:`).
pub const BUILTINS: &[&str] = &[
    "assert", "assert/strict", "async_hooks", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram", "diagnostics_channel", "dns", "dns/promises", "domain",
    "events", "fs", "fs/promises", "http", "http2", "https", "inspector", "module", "net", "os", "path", "path/posix", "path/win32", "perf_hooks", "process", "punycode", "querystring",
    "readline", "readline/promises", "repl", "sea", "sqlite", "stream", "stream/consumers", "stream/promises", "stream/web", "string_decoder", "test", "timers", "timers/promises", "tls", "tty", "url", "util",
    "util/types", "v8", "vm", "wasi", "worker_threads", "zlib",
];

/// The built-in module a specifier names (`node:` stripped), or None. `node:`-only modules (`node:test`, `node:sea`,
/// `node:sqlite`) count only with the prefix.
pub fn builtin_name(spec: &str) -> Option<&'static str> {
    let (s, prefixed) = match spec.strip_prefix("node:") {
        Some(s) => (s, true),
        None => (spec, false),
    };
    if !prefixed && matches!(s, "test" | "sea" | "sqlite") {
        return None;
    }
    BUILTINS.iter().copied().find(|b| *b == s)
}

/// The directory holding `lib/` (`lib/node` lives under it): TSN_LIB, else `<exe>/../../../lib` when `lib/node` is
/// there, else the source tree's `lib/` at compile time.
pub fn lib_base_dir() -> String {
    if let Ok(d) = std::env::var("TSN_LIB") {
        return d.trim_end_matches('/').to_string();
    }
    if let Ok(exe) = std::env::current_exe() {
        let exe = exe.canonicalize().unwrap_or(exe);
        let mut cur = exe.parent();
        while let Some(p) = cur {
            let d = p.join("lib");
            if d.join("node").is_dir() {
                return d.to_string_lossy().into_owned();
            }
            cur = p.parent();
        }
    }
    concat!(env!("CARGO_MANIFEST_DIR"), "/lib").to_string()
}

/// lib/node.
pub fn lib_dir() -> String {
    format!("{}node", lib_root())
}

/// lib/ (files under it may declare `__tsn2_` natives). Canonical, so it is a prefix of the program's file names even
/// when TSN_LIB has `..` or symlinks in it.
pub fn lib_root() -> String {
    let d = lib_base_dir();
    let d = std::fs::canonicalize(&d).map(|p| p.to_string_lossy().into_owned()).unwrap_or(d);
    format!("{d}/")
}

pub fn is_lib_file(f: P<SourceFile>) -> bool {
    f.file_name().starts_with(&lib_root())
}

/// The specifier of the registry of node:vm's compiled scripts (lib/node/internal/vm_scripts.ts), which the module
/// src/vmscripts.rs generates imports; and that registry's module (a key of Lib::files). Here, not in vmscripts.rs, so
/// this file builds without it (examples/snapshot).
pub const VM_SCRIPTS_SPEC: &str = "tsn:vm-scripts";
pub const VM_SCRIPTS_REGISTRY: &str = "internal/vm_scripts";

/// Globals declared by @types/node that a built-in module implements: the global's name → (module, export).
pub const GLOBALS: &[(&str, &str, &str)] = &[
    ("process", "process", "default"), ("URL", "url", "URL"), ("URLSearchParams", "url", "URLSearchParams"),
    ("Buffer", "buffer", "Buffer"),
    ("ArrayBuffer", "internal/bytes", "ArrayBuffer"),
    ("SharedArrayBuffer", "internal/bytes", "SharedArrayBuffer"),
    ("Int8Array", "internal/bytes", "Int8Array"),
    ("Uint8Array", "internal/bytes", "Uint8Array"),
    ("Uint8ClampedArray", "internal/bytes", "Uint8ClampedArray"),
    ("Int16Array", "internal/bytes", "Int16Array"),
    ("Uint16Array", "internal/bytes", "Uint16Array"),
    ("Int32Array", "internal/bytes", "Int32Array"),
    ("Uint32Array", "internal/bytes", "Uint32Array"),
    ("Float32Array", "internal/bytes", "Float32Array"),
    ("Float64Array", "internal/bytes", "Float64Array"),
    ("BigInt64Array", "internal/bytes", "BigInt64Array"),
    ("BigUint64Array", "internal/bytes", "BigUint64Array"),
    ("DataView", "internal/bytes", "DataView"),
    ("TextEncoder", "internal/bytes", "TextEncoder"),
    ("TextDecoder", "internal/bytes", "TextDecoder"),
    ("atob", "buffer", "atob"),
    ("Event", "events", "Event"),
    ("CustomEvent", "events", "CustomEvent"),
    ("EventTarget", "events", "EventTarget"),
    ("DOMException", "events", "DOMException"),
    ("AbortController", "events", "AbortController"),
    ("AbortSignal", "events", "AbortSignal"),
    ("structuredClone", "events", "structuredClone"),
    ("navigator", "events", "navigator"),
    ("Navigator", "events", "Navigator"),
    ("Atomics", "events", "Atomics"),
    ("WebAssembly", "internal/webassembly", "WebAssembly"),
    ("btoa", "buffer", "btoa"),
    ("Intl", "internal/intl", "Intl"),
    ("Headers", "internal/fetch", "Headers"),
    ("Response", "internal/fetch", "Response"),
    ("Request", "internal/fetch", "Request"),
    ("fetch", "internal/fetch", "fetch"),
    ("Blob", "internal/blob", "Blob"),
    ("File", "internal/blob", "File"),
    ("FormData", "internal/blob", "FormData"),
    ("MessageEvent", "internal/messaging", "MessageEvent"),
    ("MessagePort", "internal/messaging", "MessagePort"),
    ("MessageChannel", "internal/messaging", "MessageChannel"),
    ("WebSocket", "internal/messaging", "WebSocket"),
    ("ReadableStream", "stream/web", "ReadableStream"),
    ("WritableStream", "stream/web", "WritableStream"),
    ("TransformStream", "stream/web", "TransformStream"),
    ("ReadableStreamDefaultReader", "stream/web", "ReadableStreamDefaultReader"),
    ("WritableStreamDefaultWriter", "stream/web", "WritableStreamDefaultWriter"),
    ("ByteLengthQueuingStrategy", "stream/web", "ByteLengthQueuingStrategy"),
    ("CountQueuingStrategy", "stream/web", "CountQueuingStrategy"),
    ("TextEncoderStream", "stream/web", "TextEncoderStream"),
    ("TextDecoderStream", "stream/web", "TextDecoderStream"),
    ("CompressionStream", "stream/web", "CompressionStream"),
    ("DecompressionStream", "stream/web", "DecompressionStream"),
    ("crypto", "crypto", "webcrypto"),
    ("Crypto", "crypto", "Crypto"),
    ("SubtleCrypto", "crypto", "SubtleCrypto"),
];

/// Library modules loaded when a source file of the program (not a library file) mentions a name: they register an
/// implementation the always-loaded module calls (fs.createReadStream, process.stdin), so programs without it do not compile
/// node:stream. Reached otherwise (a computed member name), the entry point says "not supported yet".
/// Like ON_DEMAND, with the kind of mention that counts: an identifier anywhere in code (true: `Intl.NumberFormat`, the
/// option key `currency:`), or a string literal (false: `"en-GB"`, `calendar: "iso8601"`). Intl's parts beyond what pi
/// uses (Intl, toLocaleString, localeCompare, Segmenter): pi's text has these words only in other roles (highlight.js's
/// keyword strings "NumberFormat" / "ListFormat", @smithy's function `iso8601`), so they stay out of it.
pub const ON_DEMAND_BY: &[(&str, &str, bool)] = &[
    // Intl.ListFormat / RelativeTimeFormat with their en data
    ("ListFormat", "internal/intl_rel", true),
    ("RelativeTimeFormat", "internal/intl_rel", true),
    // NumberFormat's currency / unit styles, notations and other locales (and PluralRules' other locales) with their data
    ("NumberFormat", "internal/intl_numx", true),
    ("PluralRules", "internal/intl_numx", true),
    ("currency", "internal/intl_numx", true),
    ("notation", "internal/intl_numx", true),
    ("en-GB", "internal/intl_numx", false),
    ("en-gb", "internal/intl_numx", false),
    // dates in en-GB (with its tables), the -u-ca- / -u-hc- keywords, the iso8601 calendar (the option's value or a locale's
    // keyword)
    ("en-GB", "internal/datefmt_en_gb", false),
    ("en-gb", "internal/datefmt_en_gb", false),
    ("iso8601", "internal/datefmt_x", false),
    ("ca-gregory", "internal/datefmt_x", false),
    ("hc-h12", "internal/datefmt_x", false),
    ("hc-h23", "internal/datefmt_x", false),
    // process.binding("tty_wrap") (readline-sync)
    ("tty_wrap", "internal/process_binding", false),
    // node:crypto's JWK import / export (`format: "jwk"`)
    ("jwk", "internal/crypto_jwk", false),
];

pub const ON_DEMAND: &[(&str, &str)] = &[
    ("createReadStream", "internal/fs_streams"),
    ("createWriteStream", "internal/fs_streams"),
    ("ReadStream", "internal/fs_streams"),
    ("WriteStream", "internal/fs_streams"),
    // the locale-sensitive methods with arguments / non-ASCII text need CLDR data: Intl's module (links icu)
    ("localeCompare", "internal/intl"),
    ("toLocaleString", "internal/intl"),
    ("toLocaleDateString", "internal/intl"),
    ("toLocaleTimeString", "internal/intl"),
    // Intl.Segmenter links icu's word dictionaries: only programs naming it
    ("Segmenter", "internal/intl_segmenter"),
    // fetch's transport links net/'s HTTP client (TLS included): only programs naming fetch
    ("fetch", "internal/fetch_net"),
    // node:stream's web-stream adapters (Readable / Writable / Duplex .fromWeb / .toWeb) pull in the web streams
    ("fromWeb", "internal/webstreams_adapters"),
    ("toWeb", "internal/webstreams_adapters"),
];
/// Blob.prototype.stream's web streams (internal/blob_stream.ts, 245 functions of internal/webstreams.ts): loaded when a source
/// file names `stream` and one of the ways to a Blob (internal/fetch.ts and stream/web.ts load it themselves)
const BLOB_STREAM: (&str, &[&str]) = ("stream", &["Blob", "File", "blob", "openAsBlob", "FormData", "formData", "structuredClone"]);

/// Whether text uses process.stdin / stdout / stderr as streams (internal/stdio.ts, loaded on demand): any mention of
/// `stdin`, or a mention of `stdout` / `stderr` not followed by `.write`, `.isTTY` or `.fd` (what process.ts's plain
/// write objects have). Over-approximate on purpose: a stream module too many only costs compile time.
pub fn uses_stdio_streams(text: &str) -> bool {
    if mentions(text, "stdin") {
        return true;
    }
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    ["stdout", "stderr"].iter().any(|name| {
        text.match_indices(name).any(|(i, _)| {
            let before = text[..i].chars().next_back();
            let rest = &text[i + name.len()..];
            if before.is_some_and(ident) || rest.chars().next().is_some_and(ident) {
                return false;
            }
            stdio_stream_use(rest)
        })
    })
}
/// Whether what follows a mention of stdout / stderr uses it as a stream: anything but `.write`, `.isTTY` or `.fd`
fn stdio_stream_use(rest: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    !["write", "isTTY", "fd"].iter().any(|m| {
        rest.strip_prefix('.').and_then(|r| r.strip_prefix(m)).is_some_and(|r| !r.chars().next().is_some_and(ident))
    })
}

/// uses_stdio_streams for the code of a parsed file: identifiers (with the text after them) and strings / templates. A
/// mention in a comment does not count (the library benchmarks' "timing output moved from stdout to stderr" compiled
/// node:stream, the web streams and fs into every one of them: 2.8k -> 276k lines of C for mitt).
/// `Stream.call(this, …)` / `Stream.apply(this, …)` in a file that also makes something inherit from `Stream`
/// (`inherits(X, Stream)` / `util.inherits(X, Stream)`, or `Stream.prototype`): a constructor function inheriting from the
/// legacy `require("stream")` Stream (readable-stream 2.x, which ripemd160 / hash-base load); internal/stream_call.ts makes
/// Stream callable and its prototype Node's for it. (graceful-fs's legacy-streams.js, only for Node 0.8, calls Stream
/// without inheriting from it: no reason to load the module.)
fn calls_legacy_stream_in(sf: P<SourceFile>) -> bool {
    let t = sf.text();
    if !(t.contains("Stream.call") || t.contains("Stream.apply")) || !(t.contains("inherits") || t.contains("Stream.prototype")) {
        return false;
    }
    let is_stream = |n: P<Node>| n.kind() == Kind::Identifier && n.text() == "Stream";
    let (mut calls, mut inherits) = (false, false);
    walk_code(sf.as_node(), &mut |n| match n.kind() {
        Kind::PropertyAccessExpression => {
            let pa = n.as_property_access_expression();
            if is_stream(pa.expression) {
                match pa.name.text() {
                    "call" | "apply" => calls = true,
                    "prototype" => inherits = true,
                    _ => {}
                }
            }
        }
        Kind::CallExpression => {
            let c = n.as_call_expression();
            let callee = c.expression;
            let named = match callee.kind() {
                Kind::Identifier => callee.text() == "inherits",
                Kind::PropertyAccessExpression => callee.as_property_access_expression().name.text() == "inherits",
                _ => false,
            };
            if named && c.arguments.nodes().get(1).is_some_and(|&a| is_stream(a)) {
                inherits = true;
            }
        }
        _ => {}
    });
    calls && inherits
}

fn uses_stdio_streams_in(sf: P<SourceFile>) -> bool {
    fn walk(n: P<Node>, f: &mut dyn FnMut(P<Node>) -> bool) -> bool {
        if f(n) {
            return true;
        }
        let mut found = false;
        n.for_each_child(&mut |c| {
            found = walk(c, f);
            found
        });
        found
    }
    let text = sf.text();
    if !uses_stdio_streams(text) {
        return false;
    }
    let mut names_process: Option<bool> = None;
    walk(sf.as_node(), &mut |n| match n.kind() {
        Kind::Identifier => {
            let name = n.text();
            if !matches!(name, "stdin" | "stdout" | "stderr") {
                return false;
            }
            let end = (n.end().source_offset().unwrap_or(0) as usize).min(text.len());
            name == "stdin" || !text.is_char_boundary(end) || stdio_stream_use(&text[end..])
        }
        // a string names the streams only as a key of the process object, so only in a file that names process somehow
        // (highlight.js's C++ keyword list 'stdin', 'stdout' compiled node:stream, net and fs into it; REPORT-v2size §2)
        Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail => {
            uses_stdio_streams(n.text()) && *names_process.get_or_insert_with(|| mentions_in(sf, "process", true) || names_global_object(sf) || imports_process(sf))
        }
        _ => false,
    })
}
/// Whether text names `name` as a whole identifier (`File` in `new File(` but not in `readFileSync`): a mention inside a
/// longer identifier does not pull the global's module in.
pub fn mentions(text: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

/// A string of the file is `process` / `node:process` (an import or a require of the module)
fn imports_process(sf: P<SourceFile>) -> bool {
    let mut found = false;
    walk_code(sf.as_node(), &mut |n| found |= n.kind() == Kind::StringLiteral && matches!(n.text(), "process" | "node:process"));
    found
}

/// The text of a library file without its comments (`//` and `/* */` outside strings, templates and regular expressions;
/// a `/` after an operand divides, else it starts a regular expression), for the scans above: a comment is replaced by a space.
pub fn without_comments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let (mut i, mut operand) = (0, false);
    while i < b.len() {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push(b' ');
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            out.push(b' ');
            continue;
        }
        if c == b'\'' || c == b'"' || c == b'`' || (c == b'/' && !operand) {
            // a string, a template (its substitutions are kept as text: a name there still counts) or a regular expression
            let mut class = false;
            out.push(c);
            i += 1;
            while i < b.len() {
                let d = b[i];
                out.push(d);
                i += 1;
                if d == b'\\' && i < b.len() {
                    out.push(b[i]);
                    i += 1;
                } else if c == b'/' && d == b'[' {
                    class = true;
                } else if c == b'/' && d == b']' {
                    class = false;
                } else if d == c && !class {
                    break;
                } else if d == b'\n' && c != b'`' {
                    break;
                }
            }
            operand = true;
            continue;
        }
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
        if word(c) {
            let s = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            let w = &text[s..i];
            // after these words a `/` starts a regular expression
            operand = !matches!(w, "return" | "typeof" | "case" | "in" | "of" | "new" | "delete" | "void" | "throw" | "instanceof" | "yield" | "await" | "else" | "do");
            out.extend_from_slice(w.as_bytes());
            continue;
        }
        if !c.is_ascii_whitespace() {
            operand = c == b')' || c == b']' || c == b'}';
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// The code of a file, without types (interfaces, type aliases, annotations: nothing of them runs)
fn walk_code(n: P<Node>, f: &mut dyn FnMut(P<Node>)) {
    if matches!(n.kind(), Kind::InterfaceDeclaration | Kind::TypeAliasDeclaration)
        || (n.kind() != Kind::ExpressionWithTypeArguments && tsrs_ast::is_type_node_kind(n.kind()))
    {
        return;
    }
    f(n);
    n.for_each_child(&mut |c| {
        walk_code(c, f);
        false
    });
}

/// node:crypto's functions that take a key argument or export options (KeyObject.export, Sign.sign, Verify.verify included)
const JWK_FNS: &[&str] = &["createPublicKey", "createPrivateKey", "export", "sign", "verify", "diffieHellman", "publicEncrypt", "privateDecrypt", "privateEncrypt", "publicDecrypt"];

/// Whether the file may use a JWK key (lib/node/internal/crypto_jwk.ts, loaded on demand): a call of one of JWK_FNS (any
/// receiver: the types are not known here) with an argument not provably free of `format: "jwk"`, or such a function used
/// otherwise than called (a value passed on, a renamed import or destructuring, `o["sign"]`). Provably free: literals,
/// functions, `undefined`, and object literals without spreads, getters or computed names whose `format` is a string
/// literal other than "jwk", or which have no `format` and either a `key` (a key with its options: format undefined = PEM) or
/// only such values (diffieHellman's { privateKey, publicKey }). Conservative on purpose: a module too many costs size only.
fn may_use_jwk_in(sf: P<SourceFile>) -> bool {
    let t = sf.text();
    if !JWK_FNS.iter().any(|f| if *f == "export" { t.contains(".export") || t.contains("export\"") || t.contains("export'") } else { mentions(t, f) }) {
        return false;
    }
    // the value of a string literal, else None
    fn lit(n: &Node) -> Option<String> {
        match n.kind() {
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral => Some(n.text().to_string()),
            _ => None,
        }
    }
    fn prop_name(p: P<Node>) -> Option<String> {
        let n = p.name()?;
        match n.kind() {
            Kind::Identifier | Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::NumericLiteral => Some(n.text().to_string()),
            _ => None,
        }
    }
    fn safe(e: P<Node>) -> bool {
        let e = tsrs_ast::skip_outer_expressions(e, tsrs_ast::OuterExpressionKinds::Parentheses | tsrs_ast::OuterExpressionKinds::TypeAssertions | tsrs_ast::OuterExpressionKinds::NonNullAssertions);
        match e.kind() {
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::TemplateExpression | Kind::NumericLiteral | Kind::BigIntLiteral
            | Kind::TrueKeyword | Kind::FalseKeyword | Kind::NullKeyword | Kind::RegularExpressionLiteral | Kind::ArrowFunction | Kind::FunctionExpression => true,
            Kind::Identifier => e.text() == "undefined",
            Kind::ArrayLiteralExpression => e.as_array_literal_expression().elements.nodes().iter().all(|&x| safe(x)),
            Kind::ObjectLiteralExpression => {
                let ps = e.as_object_literal_expression().properties.nodes();
                let mut format: Option<bool> = None; // Some(provably not jwk)
                let mut key = false;
                for &p in ps.iter() {
                    let Some(name) = prop_name(p) else { return false };
                    if name == "format" {
                        let ok = p.kind() == Kind::PropertyAssignment && lit(&p.as_property_assignment().initializer()).is_some_and(|v| v != "jwk");
                        format = Some(format.unwrap_or(true) && ok);
                    } else if name == "key" {
                        key = true;
                    }
                    if !matches!(p.kind(), Kind::PropertyAssignment | Kind::ShorthandPropertyAssignment | Kind::MethodDeclaration) {
                        return false; // spreads, getters / setters
                    }
                }
                match format {
                    Some(ok) => ok,
                    None => key || ps.iter().all(|&p| p.kind() == Kind::PropertyAssignment && safe(p.as_property_assignment().initializer())),
                }
            }
            _ => false,
        }
    }
    let mut found = false;
    let why = std::env::var_os("TSN_V2_WHY_JWK").is_some();
    walk_code(sf.as_node(), &mut |n| {
        if found {
            return;
        }
        if n.kind() == Kind::ElementAccessExpression {
            let k = n.as_element_access_expression().argument_expression.get();
            found = lit(k).is_some_and(|v| JWK_FNS.contains(&v.as_str()));
            return;
        }
        if n.kind() != Kind::Identifier || !JWK_FNS.contains(&n.text()) {
            return;
        }
        let Some(p) = n.parent() else { return };
        let callee = match p.kind() {
            Kind::PropertyAccessExpression if p.as_property_access_expression().name == n => {
                // `o.sign = f` defines it
                if p.parent().is_some_and(|g| g.kind() == Kind::BinaryExpression && g.as_binary_expression().operator_token.kind() == Kind::EqualsToken && g.as_binary_expression().left == p) {
                    return;
                }
                p
            }
            Kind::PropertyAssignment | Kind::PropertyDeclaration | Kind::PropertySignature | Kind::MethodDeclaration | Kind::MethodSignature | Kind::GetAccessor
            | Kind::SetAccessor | Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ClassDeclaration | Kind::Parameter | Kind::VariableDeclaration
                if p.name() == Some(n) =>
            {
                return;
            }
            // `{ sign } = ...` / `import { sign }`: the binding's own uses are checked; renamed (`{ sign: s }`, `sign as s`): not followed
            Kind::BindingElement | Kind::ImportSpecifier => {
                if p.property_name().is_some_and(|x| x == n) {
                    found = true;
                }
                return;
            }
            _ => n,
        };
        found = match callee.parent() {
            Some(c) if c.kind() == Kind::CallExpression && c.as_call_expression().expression == callee => {
                !c.as_call_expression().arguments.nodes().iter().all(|&a| safe(a))
            }
            _ => true,
        };
        if found && why {
            let end = (n.end().source_offset().unwrap_or(0) as usize).min(t.len());
            let start = t[..end].char_indices().rev().nth(60).map_or(0, |x| x.0);
            let stop = t[end..].char_indices().nth(60).map_or(t.len(), |x| end + x.0);
            eprintln!("v2: crypto_jwk: {:?}", &t[start..stop]);
        }
    });
    found
}

/// The file's code names the global object: globalThis / global / self / window / Function as an identifier that is no
/// member's and no declaration's name (as hir_gwrite.rs's file_names)
fn names_global_object(sf: P<SourceFile>) -> bool {
    let words = ["globalThis", "global", "self", "window", "Function"];
    if !words.iter().any(|w| mentions(sf.text(), w)) {
        return false;
    }
    let mut found = false;
    walk_code(sf.as_node(), &mut |n| {
        if n.kind() == Kind::Identifier
            && words.contains(&n.text())
            && !n.parent().is_some_and(|p| match p.kind() {
                Kind::PropertyAccessExpression => p.as_property_access_expression().name == n,
                Kind::PropertyAssignment | Kind::PropertySignature | Kind::PropertyDeclaration | Kind::MethodDeclaration | Kind::MethodSignature | Kind::GetAccessor | Kind::SetAccessor
                | Kind::Parameter | Kind::VariableDeclaration | Kind::BindingElement | Kind::FunctionDeclaration => p.name() == Some(n),
                _ => false,
            })
        {
            found = true;
        }
    });
    found
}

/// Whether code of a parsed file names `name`: as an identifier or inside a string or template. A mention in a comment
/// does not count (bench/vm's "fetch-decode-execute loop" linked the whole HTTP client).
fn mentions_in(sf: P<SourceFile>, name: &str, global: bool) -> bool {
    if !mentions(sf.text(), name) {
        return false;
    }
    // Types (interfaces, type aliases, annotations) are not code: nothing in them runs. For a global's name (`global`)
    // also not a mention (REPORT-v2size §2: lru-cache's `status.op = 'fetch'`, its method `#fetch` and `status.fetch`
    // linked net/'s HTTP client, 4.6 MB): the name of a member a class, an interface or an object literal declares, and
    // a property name (`x.fetch`) or a string, unless the file names the global object somehow (globalThis / global /
    // self / window / Function, as hir_gwrite.rs's file_names): reading a global through a property or a computed key
    // needs the global object in hand (`const g = globalThis; g.fetch`, `globalThis[k]`).
    let strict = global && !names_global_object(sf);
    // the file declares the name at its top level (domutils' own `function fetch(tagName, ...)`): its identifiers are that
    let top = |d: P<Node>| d.parent().is_some_and(|x| x.kind() == Kind::SourceFile);
    let declared = global
        && sf.as_node().statements().iter().any(|&s| match s.kind() {
            Kind::FunctionDeclaration | Kind::ClassDeclaration => s.name().is_some_and(|x| x.text() == name),
            Kind::VariableStatement => {
                let mut f = false;
                walk_code(s, &mut |d| f |= d.kind() == Kind::VariableDeclaration && d.name().is_some_and(|x| x.kind() == Kind::Identifier && x.text() == name) && d.parent().and_then(|l| l.parent()).is_some_and(top));
                f
            }
            _ => false,
        });
    let member_name = |n: P<Node>| {
        n.parent().is_some_and(|p| match p.kind() {
            Kind::PropertyAccessExpression => strict && p.as_property_access_expression().name == n,
            Kind::PropertyAssignment | Kind::PropertySignature | Kind::PropertyDeclaration | Kind::MethodDeclaration | Kind::MethodSignature | Kind::GetAccessor | Kind::SetAccessor => {
                global && p.name() == Some(n)
            }
            _ => false,
        })
    };
    let mut found = false;
    walk_code(sf.as_node(), &mut |n| {
        found |= match n.kind() {
            Kind::Identifier => n.text() == name && !declared && !member_name(n),
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail => !strict && mentions(n.text(), name),
            _ => false,
        }
    });
    found
}

/// `name` as an identifier in code (ident) or inside a string literal of code (!ident; as a word, see `mentions`)
fn mentions_as(sf: P<SourceFile>, name: &str, ident: bool) -> bool {
    if !mentions(sf.text(), name) {
        return false;
    }
    let mut found = false;
    walk_code(sf.as_node(), &mut |n| {
        found |= match n.kind() {
            Kind::Identifier => ident && n.text() == name,
            Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral | Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail => !ident && mentions(n.text(), name),
            _ => false,
        }
    });
    found
}

/// The bootstrap lib modules: JS built-ins written in TypeScript (lib/<name>.ts). Every program loads them and they run
/// first, in this order (before the modules implementing GLOBALS and before the program), like the engine's own setup.
pub const BOOTSTRAP: &[&str] = &["js/array", "node/internal/performance"];

/// The bootstrap modules' files (absolute paths). Every one must exist: a missing file is a build error (the program
/// would run without those built-ins), reported by the program loader with its path.
pub fn bootstrap_files() -> Vec<String> {
    BOOTSTRAP.iter().map(|m| format!("{}{m}.ts", lib_root())).collect()
}

fn module_file(dir: &str, m: &str) -> String {
    format!("{dir}/{m}.ts")
}

/// The lib/node files the program needs (absolute paths, added to the tsrs program): every
/// built-in module imported or re-exported by a source file, plus the modules implementing a global the text mentions
/// (`process`). Imports between lib files are relative and pulled in by the program loader; the texts of the lib files
/// are scanned too, so a global that only a library file uses (child_process's `URL`) gets its implementing module as well.
pub fn needed(files: &[P<SourceFile>]) -> Vec<String> {
    let dir = lib_dir();
    let mut out: Vec<String> = bootstrap_files();
    // library files whose text still has to be scanned, and those already scanned
    let mut queue: Vec<String> = out.clone();
    let mut scanned: Vec<String> = Vec::new();
    let add = |m: &str, out: &mut Vec<String>, queue: &mut Vec<String>| {
        let f = module_file(&dir, m);
        if !out.contains(&f) && std::path::Path::new(&f).is_file() {
            out.push(f.clone());
            queue.push(f);
        }
    };
    for sf in files {
        for &(g, m, _) in GLOBALS {
            if mentions_in(*sf, g, true) {
                add(m, &mut out, &mut queue);
            }
        }
        if !is_lib_file(*sf) {
            for &(g, m) in ON_DEMAND {
                if mentions_in(*sf, g, GLOBALS.iter().any(|x| x.0 == g)) {
                    add(m, &mut out, &mut queue);
                }
            }
            for &(g, m, ident) in ON_DEMAND_BY {
                if mentions_as(*sf, g, ident) {
                    add(m, &mut out, &mut queue);
                }
            }
            if mentions_in(*sf, BLOB_STREAM.0, false) && BLOB_STREAM.1.iter().any(|w| mentions_in(*sf, w, false)) {
                add("internal/blob_stream", &mut out, &mut queue);
            }
            if uses_stdio_streams_in(*sf) {
                add("internal/stdio", &mut out, &mut queue);
            }
            if may_use_jwk_in(*sf) {
                // TSN_V2_WHY_JWK=1: which files link it (stderr)
                if std::env::var_os("TSN_V2_WHY_JWK").is_some() {
                    eprintln!("v2: internal/crypto_jwk needed by {}", sf.file_name());
                }
                add("internal/crypto_jwk", &mut out, &mut queue);
            }
            if calls_legacy_stream_in(*sf) {
                add("internal/stream_call", &mut out, &mut queue);
            }
            // built-in modules loaded through createRequire / process.getBuiltinModule with a literal (hir_creq.rs)
            for m in super::npm::created_require_builtins(&[*sf]) {
                add(m, &mut out, &mut queue);
            }
            if super::npm::uses_runtime_meta_resolve(*sf) || super::npm::uses_resolver_value(*sf) {
                add("module", &mut out, &mut queue);
            }
        }
        for &s in sf.as_node().statements() {
            let spec = match s.kind() {
                Kind::ImportDeclaration => Some(s.as_import_declaration().module_specifier()),
                Kind::ExportDeclaration => s.as_export_declaration().module_specifier(),
                _ => None,
            };
            if let Some(m) = spec.and_then(|m| builtin_name(m.text())) {
                add(m, &mut out, &mut queue);
            }
        }
    }
    while let Some(f) = queue.pop() {
        if scanned.contains(&f) {
            continue;
        }
        scanned.push(f.clone());
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        // a name in a comment is no use of it (globals.ts's comment naming `process`, `URL`, `Buffer`, `Event` pulled four modules
        // into every program that loads it; REPORT-v2size §2)
        let text = without_comments(&text);
        for &(g, m, _) in GLOBALS {
            if mentions(&text, g) {
                add(m, &mut out, &mut queue);
            }
        }
        // relative imports of a library file (`from "./internal/url.ts"`): scanned in turn
        let base = std::path::Path::new(&f).parent().map(|p| p.to_path_buf()).unwrap_or_default();
        for part in text.split("from \"").skip(1) {
            let Some(spec) = part.split('"').next() else { continue };
            if spec.starts_with("./") || spec.starts_with("../") {
                if let Ok(p) = std::fs::canonicalize(base.join(spec)) {
                    queue.push(p.to_string_lossy().into_owned());
                }
            }
        }
    }
    out
}

/// The implementation modules present in the program: built-in name → source file.
#[derive(Default, Clone)]
pub struct Lib {
    pub files: FxHashMap<String, P<SourceFile>>,
    /// the bootstrap modules present, in BOOTSTRAP order
    pub bootstrap: Vec<P<SourceFile>>,
    /// global_reads per module (module_order runs several times over the same modules)
    reads: std::sync::Arc<std::sync::Mutex<FxHashMap<String, GlobalReads>>>,
    /// the GLOBALS the program may replace (hir_gwrite.rs)
    pub replaced: std::sync::Arc<rustc_hash::FxHashSet<&'static str>>,
}

type GlobalReads = Vec<(&'static str, P<SourceFile>, bool)>;

impl Lib {
    pub fn new(files: &[P<SourceFile>]) -> Lib {
        let dir = format!("{}/", lib_dir());
        let mut l = Lib::default();
        for &f in files {
            if let Some(rest) = f.file_name().strip_prefix(dir.as_str())
                && let Some(m) = rest.strip_suffix(".ts")
                && let Some(b) = builtin_name(m).or_else(|| builtin_name(&format!("node:{m}")))  // (`node:`-only: sqlite.ts)
            {
                l.files.insert(b.to_string(), f);
            } else if let Some(rest) = f.file_name().strip_prefix(dir.as_str())
                && let Some(m) = rest.strip_suffix(".ts")
                && m.starts_with("internal/")
            {
                // a global implemented by a library-internal module (GLOBALS: Headers → internal/fetch); not importable
                l.files.insert(m.to_string(), f);
            }
        }
        let root = lib_root();
        for m in BOOTSTRAP {
            let want = format!("{root}{m}.ts");
            if let Some(&f) = files.iter().find(|f| f.file_name() == want) {
                l.bootstrap.push(f);
            }
        }
        l
    }

    /// The implementation module of the built-in module `spec` names; Err(message) when there is none.
    pub fn module(&self, spec: &str) -> Option<Result<P<SourceFile>, String>> {
        if spec == VM_SCRIPTS_SPEC {
            // the registry of node:vm's compiled scripts, imported by the module src/vmscripts.rs generates
            let m = VM_SCRIPTS_REGISTRY;
            return Some(self.files.get(m).copied().ok_or_else(|| format!("v2: the built-in module {m} is missing")));
        }
        let b = builtin_name(spec)?;
        Some(self.files.get(b).copied().ok_or_else(|| format!("v2: built-in module \"{spec}\" not supported yet")))
    }
}

/// The modules that run before user code, as module order roots (mod.rs `build`), like the engine's and Node's bootstrap:
/// the bootstrap modules (BOOTSTRAP, every program), then the modules implementing a global (GLOBALS) the program uses,
/// then the ON_DEMAND modules present (only in the program when the source mentions the global / name, see `needed`);
/// each runs after its own dependencies (one module order from these roots and the entry).
/// `extra`: other files of the program whose global uses count too (CommonJS files only require() runs, modules only
/// import() loads: they are not in `order` yet).
pub fn global_roots(c: &mut tsrs_checker::Checker, lib: &Lib, order: &[P<SourceFile>], extra: &[P<SourceFile>]) -> Result<Vec<P<SourceFile>>, String> {
    if lib.bootstrap.len() != BOOTSTRAP.len() {
        // without them Array.prototype.map & co. would not exist at run time
        let missing: Vec<String> = bootstrap_files().into_iter().filter(|f| !std::path::Path::new(f).is_file()).collect();
        return Err(format!("v2: the built-in lib modules are missing: {} (TSN_LIB must name the lib directory with js/ and node/)", missing.join(", ")));
    }
    let scan: Vec<P<SourceFile>> = order.iter().chain(extra.iter().filter(|f| !order.contains(f))).copied().collect();
    let used = globals_used(c, &scan);
    let mut roots: Vec<P<SourceFile>> = lib.bootstrap.clone();
    let used_mods = GLOBALS.iter().filter(|g| used.contains(&g.0)).map(|g| g.1);
    // ON_DEMAND modules are loaded only when a source file mentions their names (`needed`): present means used
    for m in used_mods.chain(ON_DEMAND.iter().map(|x| x.1)).chain(ON_DEMAND_BY.iter().map(|x| x.1)).chain(["internal/stdio", "internal/blob_stream", "internal/stream_call"]) {
        if let Some(&f) = lib.files.get(m)
            && !roots.contains(&f)
        {
            roots.push(f);
        }
    }
    Ok(roots)
}

/// The GLOBALS the modules in `order` reference: an identifier of that name resolving to a declaration-file global (the
/// text scan of `needed` only decides which files the program loads; a mention in a comment or a local of the same name
/// does not make the module run).
fn globals_used(c: &mut tsrs_checker::Checker, order: &[P<SourceFile>]) -> Vec<&'static str> {
    fn walk(c: &mut tsrs_checker::Checker, n: P<Node>, used: &mut Vec<&'static str>) {
        if n.kind() == Kind::Identifier {
            if let Some(&(g, _, _)) = GLOBALS.iter().find(|x| x.0 == n.text()) {
                if !used.contains(&g) {
                    // a declaration-file global, or a name with no symbol: the property of an `any` value
                    // (`(globalThis as any).process` reads the global object, where the module puts it)
                    let global = c.get_symbol_at_location_exported(n).is_none_or(|sym| {
                        sym.declarations().iter().any(|&d| tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.is_declaration_file()))
                    });
                    if global {
                        used.push(g);
                    }
                }
            }
            return;
        }
        // a literal name in `o["URL"]` / `"URL" in o`: the global object read by a computed name (`globalThis[k]` with a
        // name only known at run time is not seen: such a global is there only when the program names it)
        let key = match n.kind() {
            Kind::ElementAccessExpression => Some(n.as_element_access_expression().argument_expression.get()),
            Kind::BinaryExpression if n.as_binary_expression().operator_token.kind() == Kind::InKeyword => Some(n.as_binary_expression().left.get()),
            _ => None,
        };
        if let Some(k) = key
            && matches!(k.kind(), Kind::StringLiteral | Kind::NoSubstitutionTemplateLiteral)
            && let Some(&(g, _, _)) = GLOBALS.iter().find(|x| x.0 == k.text())
            && !used.contains(&g)
        {
            used.push(g);
        }
        n.for_each_child(&mut |ch| {
            walk(c, ch, used);
            false
        });
    }
    let mut used = Vec::new();
    for &f in order {
        walk(c, f.as_node(), &mut used);
        if used.len() == GLOBALS.len() {
            break;
        }
    }
    used
}

/// The globals module `f` reads that a lib module provides (GLOBALS), with their provider modules and whether some read
/// runs when `f` itself is evaluated (module top level, static field initializers / blocks: not inside a function or an
/// instance member). mod.rs module_order makes each provider a dependency of `f` (an import edge): providers run first.
/// Only built-in modules are scanned: the program's own modules run after every provider anyway (the providers are
/// module order roots before the entry, and no lib module imports a program module) — scanning all of them cost pi
/// 3.7 s of module order.
pub fn global_reads(c: &mut tsrs_checker::Checker, lib: &Lib, f: P<SourceFile>) -> GlobalReads {
    if !is_lib_file(f) {
        return Vec::new();
    }
    if let Some(r) = lib.reads.lock().unwrap().get(f.file_name()) {
        return r.clone();
    }
    fn walk(c: &mut tsrs_checker::Checker, n: P<Node>, init: bool, out: &mut Vec<(&'static str, bool)>) {
        if n.kind() == Kind::Identifier {
            if let Some(&(g, _, _)) = GLOBALS.iter().find(|x| x.0 == n.text()) {
                let seen = out.iter().position(|x| x.0 == g);
                if seen.is_none_or(|i| init && !out[i].1) {
                    let global = c.get_symbol_at_location_exported(n).is_none_or(|sym| {
                        sym.declarations().iter().any(|&d| tsrs_ast::get_source_file_of_node(d).is_some_and(|f| f.is_declaration_file()))
                    });
                    if global {
                        match seen {
                            Some(i) => out[i].1 = true,
                            None => out.push((g, init)),
                        }
                    }
                }
            }
            return;
        }
        let lazy = matches!(n.kind(), Kind::FunctionDeclaration | Kind::FunctionExpression | Kind::ArrowFunction | Kind::MethodDeclaration | Kind::Constructor | Kind::GetAccessor | Kind::SetAccessor)
            || (n.kind() == Kind::PropertyDeclaration && !tsrs_ast::has_static_modifier(n));
        n.for_each_child(&mut |ch| {
            walk(c, ch, init && !lazy, out);
            false
        });
    }
    let mut reads = Vec::new();
    walk(c, f.as_node(), true, &mut reads);
    let r: GlobalReads = reads.into_iter().filter_map(|(g, init)| GLOBALS.iter().find(|x| x.0 == g).and_then(|x| lib.files.get(x.1)).map(|&m| (g, m, init))).filter(|x| x.1 != f).collect();
    lib.reads.lock().unwrap().insert(f.file_name().to_string(), r.clone());
    r
}

/// The module specifier of the import / export declaration an alias declaration (import specifier, namespace import,
/// default import clause, export specifier) belongs to.
pub fn alias_module_spec(d: P<Node>) -> Option<P<Node>> {
    let mut n = d;
    loop {
        match n.kind() {
            Kind::ImportDeclaration => return Some(n.as_import_declaration().module_specifier()),
            Kind::ExportDeclaration => return n.as_export_declaration().module_specifier(),
            Kind::SourceFile => return None,
            _ => n = n.parent()?,
        }
    }
}

/// Whether `n` is a declaration of a `__tsn2_` native: `declare function __tsn2_xxx(...)` with no body.
pub fn native_name(d: P<Node>) -> Option<String> {
    if d.kind() != Kind::FunctionDeclaration || d.body().is_some() {
        return None;
    }
    let name = d.name()?.text().to_string();
    name.starts_with("__tsn2_").then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(builtin_name("node:fs"), Some("fs"));
        assert_eq!(builtin_name("fs/promises"), Some("fs/promises"));
        assert_eq!(builtin_name("test"), None);
        assert_eq!(builtin_name("node:test"), Some("test"));
        assert_eq!(builtin_name("./fs"), None);
    }

    /// Every `declare function __tsn2_x` in lib has its C definition in rt (a missing one is a C compile failure
    /// of every program that loads the module, which generated C must never be).
    #[test]
    fn natives_defined() {
        fn files(dir: &std::path::Path, ext: &str, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    files(&p, ext, out);
                } else if p.extension().is_some_and(|x| x == ext) {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut rt = String::new();
        let mut hs = Vec::new();
        files(&root.join("rt"), "h", &mut hs);
        for h in hs {
            rt.push_str(&std::fs::read_to_string(h).unwrap());
        }
        let mut ts = Vec::new();
        files(&root.join("lib"), "ts", &mut ts);
        let mut missing = Vec::new();
        for f in ts {
            let text = std::fs::read_to_string(&f).unwrap();
            for part in text.split("declare function ").skip(1) {
                let name: String = part.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if name.starts_with("__tsn2_") && !rt.contains(&format!(" {name}(")) {
                    missing.push(format!("{name} ({})", f.display()));
                }
            }
        }
        assert!(missing.is_empty(), "natives declared in lib without a definition in rt: {missing:?}");
    }
}
