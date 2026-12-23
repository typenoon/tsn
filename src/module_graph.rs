//! Normalized literal edges from the compiler's live module tables.
use crate::module_components::{CycleEvent, evaluation_events};
use crate::{compile, nodelib, npm, resolve, snapshot};
use std::io::{BufRead, BufReader, BufWriter, Error, Read, Result, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use tsrs_ast::SourceFile;
use tsrs_checker::Checker;
use tsrs_core::P;

pub const CHECK: &str = "TSN_MODULE_GRAPH_CHECK";
const KINDS: [&str; 4] = ["import", "export", "dynamic", "require"];

// JSON.stringify uses short escapes for backspace and form feed. Keep the
// canonical wire encoding local to this protocol, independent of diag output.
fn quote(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c < ' ' => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn npm_target(target: &npm::Target) -> (&'static str, Option<&str>) {
    match target {
        npm::Target::Esm(f) => ("esm", Some(f.file_name())),
        npm::Target::Cjs(f) => ("cjs", Some(f.file_name())),
        npm::Target::Json(path) => ("json", Some(path)),
        npm::Target::Text(path) => ("text", Some(path)),
        npm::Target::NativeAddon(path) => ("native-addon", Some(path)),
    }
}

pub fn write_reference(
    dir: &Path,
    checker: &mut Checker,
    files: &[P<SourceFile>],
    lib: &nodelib::Lib,
    npm: &npm::Modules,
) -> Result<()> {
    let mut out = BufWriter::new(std::fs::File::create(dir.join("rust.ndjson"))?);
    reference(checker, &sources(files), lib, npm, |_, fields| {
        for (_, value) in fields {
            out.write_all(value.as_bytes())?;
        }
        Ok(())
    })?;
    out.flush()
}

fn sources(files: &[P<SourceFile>]) -> Vec<P<SourceFile>> {
    let mut sources: Vec<_> = files.iter().copied().filter(|f| !f.is_declaration_file()).collect();
    sources.sort_by(|a, b| a.file_name().cmp(b.file_name()));
    sources
}

// Keep the exporter and the live gate on the exact same reference path.
fn reference(
    checker: &mut Checker,
    sources: &[P<SourceFile>],
    lib: &nodelib::Lib,
    npm: &npm::Modules,
    mut emit: impl FnMut(&str, &[(&str, String)]) -> Result<()>,
) -> Result<()> {
    use compile::ImportTarget;
    for &file in sources {
        let from = quote(file.file_name());
        for (spec, loader, kind) in snapshot::literal_sites(checker, file) {
            let text = spec.text();
            let required;
            let required_builtin;
            let imported;
            let (label, target) = if loader == resolve::Kind::Require {
                if !npm.is_cjs(file) && !file.file_name().ends_with(".cts") {
                    continue;
                }
                required = npm.required(file.file_name(), text);
                match &required {
                    Some(Ok(t)) => npm_target(t),
                    Some(Err(_)) => ("unresolved", None),
                    None => {
                        required_builtin = lib.module(text);
                        match &required_builtin {
                            Some(Ok(t)) => ("builtin", Some(t.file_name())),
                            _ => ("unresolved", None),
                        }
                    }
                }
            } else {
                imported = compile::import_target(checker, lib, npm, file, spec, kind == 2);
                match &imported {
                    Ok(Some(ImportTarget::Builtin(t))) => ("builtin", Some(t.file_name())),
                    Ok(Some(ImportTarget::Checker(t))) if !t.is_declaration_file() => {
                        ("checker", Some(t.file_name()))
                    }
                    Ok(Some(ImportTarget::Npm(t))) => npm_target(t),
                    Ok(None) => ("unknown-builtin", None),
                    _ => ("unresolved", None),
                }
            };
            let kind = KINDS[kind as usize];
            let start = spec.loc().source_pos().unwrap_or(u32::MAX);
            let end = spec.loc().source_end().unwrap_or(u32::MAX);
            let target = target.map_or_else(|| "null".to_string(), quote);
            let location = format!("{from}:{start}..{end} ({kind}, Rust {label})");
            emit(&location, &[
                ("importer", format!("[{from},")),
                ("start", format!("{start},")),
                ("end", format!("{end},")),
                ("site kind", format!("\"{kind}\",")),
                ("specifier", format!("{},", quote(text))),
                ("target kind", format!("\"{label}\",")),
                ("destination", format!("{target}]\n")),
            ])?;
        }
    }
    Ok(())
}

pub struct Plan {
    pub roots: Vec<u32>,
    pub skip_startup: bool,
    pub order: Vec<u32>,
}

pub struct CheckedGraph {
    pub ranks: Vec<usize>,
    pub exposed: Vec<bool>,
    pub events: Vec<Vec<CycleEvent>>,
}

fn indices(out: &mut Vec<u8>, row: &[u32]) -> Result<()> {
    out.push(b'[');
    for (j, v) in row.iter().enumerate() {
        if j != 0 { out.push(b','); }
        write!(out, "{v}")?;
    }
    out.push(b']');
    Ok(())
}

// The general TSNS snapshot includes entire source files, diagnostics and type
// strings. Send only the syntax facts and checker fallback needed by graph.ts.
// In particular, do not send the live npm table or per-site answers or component ranks.
fn request(checker: &mut Checker, sources: &[P<SourceFile>], npm: &npm::Modules, emitted: &[P<SourceFile>], deps: &[Vec<u32>], plans: &[Plan]) -> Result<Vec<u8>> {
    let emitted: rustc_hash::FxHashSet<_> = emitted.iter().copied().collect();
    let ids: rustc_hash::FxHashMap<_, _> =
        sources.iter().enumerate().map(|(i, f)| (f.file_name(), i)).collect();
    let mut out = br#"{"files":["#.to_vec();
    for (i, &file) in sources.iter().enumerate() {
        if i != 0 {
            out.push(b',');
        }
        let path = quote(file.file_name());
        let esm = npm::has_esm_syntax(file);
        let runtime = emitted.contains(&file);
        let decorated = crate::decorators::first(file).is_some();
        write!(out, r#"{{"path":{path},"esmSyntax":{esm},"runtime":{runtime},"decorated":{decorated},"#)?;
        // Give the helper the emit inputs. It reconstructs the mapping
        // between the original checker sites and the virtual JS files.
        if let Some(source) = crate::decorators::source(file.file_name()) {
            let format = match source.format {
                Some(resolve::Format::Esm) => r#""esm""#,
                Some(resolve::Format::Cjs) => r#""cjs""#,
                _ => "null",
            };
            write!(out, r#""emit":{{"source":{},"format":{format},"imports":["#, quote(&source.path))?;
            let mut imports: Vec<_> = source.imports.iter().collect();
            imports.sort_unstable();
            for (j, (spec, target)) in imports.into_iter().enumerate() {
                if j != 0 { out.push(b','); }
                write!(out, "[{},{}]", quote(spec), quote(target))?;
            }
            out.extend_from_slice(b"]},");
        }
        out.extend_from_slice(br#""sites":["#);
        for (j, (spec, loader, kind)) in snapshot::literal_sites(checker, file).enumerate() {
            if j != 0 {
                out.push(b',');
            }
            let target = snapshot::checker_source(checker, spec)
                .flatten()
                .and_then(|f| ids.get(f.file_name()).copied())
                .unwrap_or(u32::MAX as usize);
            let flags = snapshot::site_flags(spec, kind, npm.ts_subpaths.contains(file.file_name()));
            let start = spec.loc().source_pos().unwrap_or(u32::MAX);
            let end = spec.loc().source_end().unwrap_or(u32::MAX);
            let kind = KINDS[kind as usize];
            let loader = if loader == resolve::Kind::Require { "require" } else { "import" };
            let text = quote(spec.text());
            write!(out, r#"{{"start":{start},"end":{end},"kind":"{kind}","loader":"{loader}","#)?;
            write!(out, r#""text":{text},"target":{target},"json":{},"textAttribute":{},"probeSubpath":{}}}"#,
                flags & 1 != 0, flags & 2 != 0, flags & 4 != 0)?;
        }
        out.extend_from_slice(b"]}");
    }
    // Send only ordered adjacency and the roots, never the expected postorders.
    out.extend_from_slice(br#"],"deps":["#);
    for (i, row) in deps.iter().enumerate() {
        if i != 0 { out.push(b','); }
        indices(&mut out, row)?;
    }
    out.extend_from_slice(br#"],"plans":["#);
    for (i, plan) in plans.iter().enumerate() {
        if i != 0 { out.push(b','); }
        out.extend_from_slice(br#"{"roots":"#);
        indices(&mut out, &plan.roots)?;
        write!(out, r#","skipStartup":{}}}"#, plan.skip_startup)?;
    }
    out.extend_from_slice(b"]}");
    Ok(out)
}

// Bound each read by the expected row. Never copy helper output into diagnostics.
fn expect_row(reader: &mut impl BufRead, fields: &[(&str, String)], location: &str) -> Result<()> {
    let size: usize = fields.iter().map(|(_, value)| value.len()).sum();
    let mut row = Vec::new();
    reader.take(size as u64).read_until(b'\n', &mut row)?;
    if row.is_empty() {
        return Err(Error::other(format!("missing {location}")));
    }
    let mut rest = row.as_slice();
    for (name, value) in fields {
        rest = rest.strip_prefix(value.as_bytes())
            .ok_or_else(|| Error::other(format!("mismatch at {location}, field {name}")))?;
    }
    Ok(())
}

fn check_orders(
    reader: &mut impl BufRead, plans: &[Plan], deps: &[Vec<u32>], ranks: &[usize],
    watch: impl Fn(u32) -> bool,
) -> Result<Vec<Vec<CycleEvent>>> {
    use CycleEvent::{Commit, Enter};
    use std::fmt::Write as _;
    let mut schedules = Vec::with_capacity(plans.len());
    for (i, plan) in plans.iter().enumerate() {
        let mut line = String::from("TSN-ORDER/1");
        for id in &plan.order {
            write!(&mut line, " {id}").unwrap();
        }
        line.push('\n');
        expect_row(reader, &[("order", line)], &format!("evaluation plan {}", i + 1))?;

        // Check the complete schedule, including unobserved members. The
        // helper groups entries by component. Our independent DFS uses one
        // pending stack. Match canonical bytes before keeping the projection
        // used by lowering, without parsing untrusted offsets as indices.
        let order: Vec<_> = plan.order.iter().map(|&id| id as usize).collect();
        let roots: Vec<_> = plan.roots.iter().map(|&id| id as usize).collect();
        let mut keep = vec![false; order.len()];
        let events = evaluation_events(deps, ranks, &order, &roots, |member, multi| {
            // Only later loads need to replay a whole component's failure.
            keep[member] = (i != 0 && multi) || watch(plan.order[member]);
            true
        });
        let mut line = String::from("TSN-EVENTS/1");
        let mut selected = Vec::new();
        for event in events {
            let (sign, at, member) = match event {
                Enter { at, member } => ('+', at, member),
                Commit { at, member } => ('-', at, member),
            };
            write!(&mut line, " {sign}{at}:{member}").unwrap();
            if keep[member] { selected.push(event); }
        }
        line.push('\n');
        expect_row(reader, &[("events", line)], &format!("evaluation events for plan {}", i + 1))?;
        schedules.push(selected);
    }
    Ok(schedules)
}

// TypeScript uses individual edges. Check its answer against whole component
// spans on each verified walk before trusting either a set or a cleared bit.
fn read_exposed(reader: &mut impl BufRead, deps: &[Vec<u32>], ranks: &[usize], plans: &[Plan]) -> Result<Vec<bool>> {
    const PREFIX: &[u8] = b"TSN-EXPOSED/1 ";
    let mut line = Vec::new();
    let size = PREFIX.len() + deps.len() + 1;
    reader.take(size as u64).read_until(b'\n', &mut line)?;
    if line.len() != size || !line.starts_with(PREFIX) || !line.ends_with(b"\n") {
        return Err(Error::other("invalid module exposure certificate"));
    }
    let mut expected = vec![false; deps.len()];
    for plan in plans {
        let order: Vec<_> = plan.order.iter().map(|&id| id as usize).collect();
        crate::module_components::mark_exposed(deps, ranks, &order, |i| expected[i] = true);
    }
    line[PREFIX.len()..size - 1].iter().enumerate().map(|(i, &bit)| {
        if bit != b'0' + u8::from(expected[i]) {
            return Err(Error::other(format!("module exposure mismatch at vertex {i}")));
        }
        Ok(bit == b'1')
    }).collect()
}

pub fn cross_check(
    helper: &Path,
    checker: &mut Checker,
    files: &[P<SourceFile>],
    lib: &nodelib::Lib,
    npm: &npm::Modules,
    emitted: &[P<SourceFile>],
    deps: &[Vec<u32>],
    plans: &[Plan],
    watch: impl Fn(u32) -> bool,
) -> Result<CheckedGraph> {
    let sources = sources(files);
    let input = request(checker, &sources, npm, emitted, deps, plans)?;
    // Always use a prebuilt executable, never invoke a nested build. Clear
    // inherited compiler controls (including CHECK) even for a wrapper.
    let helper = helper.canonicalize().map_err(|e| Error::other(format!("cannot locate helper: {e}")))?;
    let mut child = Command::new(helper)
        .arg("--check-v2")
        .arg(nodelib::lib_dir())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn().map_err(|e| Error::other(format!("cannot start helper: {e}")))?;
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    // Drain both pipes concurrently even if a wrong helper writes before reading.
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let mut count = 0;
    let checked = reference(checker, &sources, lib, npm, |location, fields| {
        count += 1;
        expect_row(&mut reader, fields, &format!("edge {count} in {location}"))
    }).and_then(|()| {
        // Require an explicit trailer even for a program with no edges.
        let trailer = [("count", format!("TSN-GRAPH/2 {count}\n"))];
        expect_row(&mut reader, &trailer, &format!("trailer after edge {count}"))?;
        let ranks = crate::module_components::read_ranks(&mut reader, deps)?;
        let events = check_orders(&mut reader, plans, deps, &ranks, watch)?;
        let exposed = read_exposed(&mut reader, deps, &ranks, plans)?;
        if !reader.fill_buf()?.is_empty() {
            return Err(Error::other(format!("unexpected output after {count} edges")));
        }
        Ok(CheckedGraph { ranks, exposed, events })
    });
    if checked.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let sent = writer.join().map_err(|_| Error::other("input writer failed"))?;
    let graph = checked?;
    if !status.success() {
        return Err(Error::other(format!("helper failed ({status})")));
    }
    sent?;
    eprintln!("tsn: module graph cross-check passed (files={}, edges={count})", sources.len());
    eprintln!("tsn: verified module components (modules={})", graph.ranks.len());
    eprintln!("tsn: verified module evaluation order (plans={})", plans.len());
    eprintln!("tsn: verified module evaluation events (plans={})", graph.events.len());
    eprintln!("tsn: verified early module reads (exposed={})", graph.exposed.iter().filter(|&&b| b).count());
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_includes_siblings_and_unions_separate_walks() {
        // 0 visits 1 then 2. A callback from 1 through 0 can read 2.
        // 3 was skipped at startup and exposed only on the lazy walk.
        let deps = [vec![1, 2], vec![0], vec![], vec![0, 3], vec![]];
        let ranks = crate::module_components::native_ranks(&deps);
        let plans = [
            Plan { roots: vec![0], skip_startup: false, order: vec![1, 2, 0] },
            Plan { roots: vec![3], skip_startup: true, order: vec![3] },
        ];
        let read = |s: &str| read_exposed(&mut s.as_bytes(), &deps, &ranks, &plans);
        assert_eq!(read("TSN-EXPOSED/1 11110\n").unwrap(), [true, true, true, true, false]);
        for bad in ["11110", "1111\n", "111100\n", "11110\r\n", "11010\n", "11100\n", "11111\n", "1111x\n"] {
            assert!(read(&format!("TSN-EXPOSED/1 {bad}")).is_err());
        }
        assert!(read("TSN-EXPOSED/2 11110\n").is_err());
        assert!(read_exposed(&mut &b"TSN-EXPOSED/1 \n"[..], &[], &[], &[]).unwrap().is_empty());
    }

    #[test]
    fn orders_require_exact_ids_and_one_line_per_plan_even_when_empty() {
        let deps = [vec![1], vec![2], vec![]];
        let ranks = [0, 1, 2];
        let plans = [
            Plan { roots: vec![0], skip_startup: false, order: vec![2, 1, 0] },
            Plan { roots: vec![1], skip_startup: true, order: vec![] },
        ];
        let read = |r: &mut &[u8]| check_orders(r, &plans, &deps, &ranks, |_| false);
        let events = "TSN-EVENTS/1 +0:2 +0:1 +0:0 -1:0 -2:1 -3:2\n";
        let rows = format!("TSN-ORDER/1 2 1 0\n{events}TSN-ORDER/1\nTSN-EVENTS/1\n");
        let input = format!("{rows}extra");
        let mut valid = input.as_bytes();
        assert_eq!(read(&mut valid).unwrap(), [vec![], vec![]]);
        assert_eq!(valid, b"extra");
        for bad in ["1 2 0", "2 1 0 0", "2 0", "2 01 0", "2 1 0 "] {
            assert!(read(&mut rows.replace("2 1 0", bad).as_bytes()).is_err());
        }
        for bad in ["-0:2", "+0:1", "+0:02", "+00:2", "+0:9999999999999", "+1:2", "+0:2 ", ""] {
            assert!(read(&mut rows.replace("+0:2", bad).as_bytes()).is_err());
        }
        for end in 0..rows.len() { assert!(read(&mut &rows.as_bytes()[..end]).is_err()); }
    }

    #[test]
    fn identical_postorders_can_have_different_entry_times() {
        use CycleEvent::{Commit, Enter};
        let deps = [vec![], vec![0]];
        let plans = [
            Plan { roots: vec![0, 1], skip_startup: false, order: vec![0, 1] },
            Plan { roots: vec![1], skip_startup: false, order: vec![0, 1] },
        ];
        let roots = "TSN-ORDER/1 0 1\nTSN-EVENTS/1 +0:0 -1:0 +1:1 -2:1\n";
        let load = "TSN-ORDER/1 0 1\nTSN-EVENTS/1 +0:1 +0:0 -1:0 -2:1\n";
        let read = |s: &str| check_orders(&mut s.as_bytes(), &plans, &deps, &[1, 0], |v| v == 1);
        assert_eq!(read(&format!("{roots}{load}")).unwrap(), [
            vec![Enter { at: 1, member: 1 }, Commit { at: 2, member: 1 }],
            vec![Enter { at: 0, member: 1 }, Commit { at: 2, member: 1 }],
        ]);
        assert!(read(&format!("{roots}{roots}")).is_err());
        assert!(read(&format!("{load}{roots}")).is_err());
    }

    #[test]
    fn wire_strings_match_json_stringify() {
        assert_eq!(quote("é\"\\\x08\x0c\n\r\t\x00"), r#""é\"\\\b\f\n\r\t\u0000""#);
        assert_eq!(quote(r"\u0008"), r#""\\u0008""#);
    }

    #[test]
    fn bounded_row_comparison_rejects_bad_framing_and_names_the_field() {
        let fields = [("site", "[1,".into()), ("target", "2]\n".into())];
        let mut valid = &b"[1,2]\nnext"[..];
        expect_row(&mut valid, &fields, "edge").unwrap();
        assert_eq!(valid, b"next");
        for bad in ["[1,2]", "[1,2]x\n", "[1,20]\n", "[1,\n", "[1,\x00]\n"] {
            let error = expect_row(&mut bad.as_bytes(), &fields, "edge").unwrap_err();
            assert_eq!(error.to_string(), "mismatch at edge, field target");
        }
    }
}
