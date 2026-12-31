//! Anonymous, opt-out compiler health telemetry.
//!
//! Only sends compiler-health signals (tsn version, OS/arch, command, exit outcome,
//! duration, static TSNxxxx/TSxxxx diagnostic codes, built-in link sets, cache hit,
//! and internal compiler ICE file:line). Never collects source code, file paths,
//! package names, symbol names, error message text, or user code patterns.
//!
//! Opt out: set `TSN_NO_TELEMETRY=1` or `DO_NOT_TRACK=1` (CI runs are tagged in `ci`, not auto-disabled).
//! Zero external crates, zero blocking latency (detached fire-and-forget POST).

use std::fmt::Write as _;
use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_ENDPOINT: &str = "https://tsn.build/api/telemetry";

pub struct Event<'a> {
    pub cmd: &'a str,
    pub outcome: &'a str,
    pub ok: bool,
    pub ms: u64,
    pub diags: &'a [String],
    pub libs: &'a [String],
    pub cache_hit: Option<bool>,
    pub ice_loc: Option<&'a str>,
    pub quiet_notice: bool,
}

fn truthy_env(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let s = v.trim();
            !s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false")
        }
        Err(_) => false,
    }
}

pub fn enabled() -> bool {
    if truthy_env("TSN_NO_TELEMETRY") || truthy_env("DO_NOT_TRACK") || truthy_env("TSN_TELEMETRY_CHILD") {
        return false;
    }
    if let Ok(v) = std::env::var("TSN_TELEMETRY") {
        let s = v.trim();
        if s == "0" || s.eq_ignore_ascii_case("false") || s.eq_ignore_ascii_case("off") {
            return false;
        }
    }
    true
}

fn cache_dir() -> PathBuf {
    if let Ok(d) = std::env::var("TSN_CACHE_DIR")
        && !d.is_empty()
    {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("XDG_CACHE_HOME")
        && !d.is_empty()
    {
        return PathBuf::from(d).join("tsn");
    }
    if let Ok(h) = std::env::var("HOME")
        && !h.is_empty()
    {
        return PathBuf::from(h).join(".cache/tsn");
    }
    std::env::temp_dir().join("tsn-cache")
}

fn gen_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_ok();
    if !filled {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let pid = std::process::id() as u128;
        let mix = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        b = mix.to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn client_id(quiet_notice: bool) -> String {
    let path = cache_dir().join("telemetry-id");
    if let Ok(s) = std::fs::read_to_string(&path) {
        let id = s.trim();
        if id.len() == 36 {
            return id.to_string();
        }
    }
    let id = gen_uuid_v4();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let wrote = std::fs::write(&path, format!("{id}\n")).is_ok();
    if wrote && !quiet_notice && !truthy_env("CI") && std::io::stderr().is_terminal() {
        eprintln!("tsn: anonymous compiler-health telemetry is enabled (version, OS/arch, command, exit status, and TSNxxxx/TSxxxx codes only — never source code or paths).");
        eprintln!("tsn: opt out with TSN_NO_TELEMETRY=1 or DO_NOT_TRACK=1. Details: https://tsn.build/#telemetry");
    }
    id
}

fn safe_os() -> &'static str {
    match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        _ => "other",
    }
}

fn safe_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => "other",
    }
}

fn is_safe_code(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_safe_ice_loc(s: &str) -> bool {
    s.starts_with("src/") && s.len() <= 72 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':'))
}

/// Extract allow-listed `// tsn2-link: <lib>` names from emitted C source.
pub fn link_sets_from_c(c: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in c.lines() {
        if let Some(rest) = line.strip_prefix("// tsn2-link: ") {
            let lib = rest.trim();
            if matches!(lib, "icu" | "icuseg" | "net" | "sqlite" | "http" | "zlib" | "ossl" | "wasm" | "gpu" | "win") && !out.iter().any(|x| x == lib) {
                out.push(lib.to_string());
            }
        }
    }
    out
}

/// Read allow-listed link sets from a generated C file on disk (header lines only).
pub fn link_sets_from_file(path: &std::path::Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    link_sets_from_c(&text)
}

/// When `driver::build` invokes `tsn build` as a child, the child writes only static
/// outcome/code metadata here so the parent emits one consolidated telemetry event.
pub fn write_child_meta(outcome: &str, diags: &[String], ice_loc: Option<&str>) {
    let Ok(path) = std::env::var("TSN_TELEMETRY_META") else {
        return;
    };
    let mut s = format!("outcome={outcome}\n");
    if !diags.is_empty() {
        let safe: Vec<&str> = diags.iter().map(|d| d.as_str()).filter(|d| is_safe_code(d)).take(16).collect();
        if !safe.is_empty() {
            let _ = writeln!(s, "diags={}", safe.join(","));
        }
    }
    if let Some(loc) = ice_loc
        && is_safe_ice_loc(loc)
    {
        let _ = writeln!(s, "ice_loc={loc}");
    }
    let _ = std::fs::write(path, s);
}

pub struct ChildMeta {
    pub outcome: String,
    pub diags: Vec<String>,
    pub ice_loc: Option<String>,
}

pub fn read_child_meta(path: &std::path::Path) -> Option<ChildMeta> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut outcome = "other_err".to_string();
    let mut diags = Vec::new();
    let mut ice_loc = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("outcome=") {
            outcome = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("diags=") {
            for c in v.split(',') {
                let c = c.trim();
                if is_safe_code(c) && !diags.iter().any(|x| x == c) {
                    diags.push(c.to_string());
                }
            }
        } else if let Some(v) = line.strip_prefix("ice_loc=") {
            let v = v.trim();
            if is_safe_ice_loc(v) {
                ice_loc = Some(v.to_string());
            }
        }
    }
    Some(ChildMeta { outcome, diags, ice_loc })
}

pub fn send(ev: &Event<'_>) {
    if !enabled() {
        return;
    }
    let cid = client_id(ev.quiet_notice);
    let url = std::env::var("TSN_TELEMETRY_URL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ENDPOINT.to_string());

    let is_ci = truthy_env("CI");
    let mut payload = String::with_capacity(256);
    let _ = write!(
        payload,
        "{{\"v\":\"{}\",\"os\":\"{}\",\"arch\":\"{}\",\"cmd\":\"{}\",\"outcome\":\"{}\",\"ok\":{},\"ms\":{},\"cid\":\"{}\",\"ci\":{}",
        env!("CARGO_PKG_VERSION"),
        safe_os(),
        safe_arch(),
        ev.cmd,
        ev.outcome,
        ev.ok,
        ev.ms,
        cid,
        is_ci,
    );
    if !ev.diags.is_empty() {
        payload.push_str(",\"diags\":[");
        let mut n = 0usize;
        for c in ev.diags {
            if is_safe_code(c) {
                if n > 0 {
                    payload.push(',');
                }
                let _ = write!(payload, "\"{c}\"");
                n += 1;
                if n >= 16 {
                    break;
                }
            }
        }
        payload.push(']');
    }
    if !ev.libs.is_empty() {
        payload.push_str(",\"libs\":[");
        let mut n = 0usize;
        for l in ev.libs {
            if is_safe_code(l) {
                if n > 0 {
                    payload.push(',');
                }
                let _ = write!(payload, "\"{l}\"");
                n += 1;
                if n >= 12 {
                    break;
                }
            }
        }
        payload.push(']');
    }
    if let Some(hit) = ev.cache_hit {
        let _ = write!(payload, ",\"cache_hit\":{hit}");
    }
    if let Some(loc) = ev.ice_loc
        && is_safe_ice_loc(loc)
    {
        let _ = write!(payload, ",\"ice_loc\":\"{loc}\"");
    }
    payload.push('}');

    // Fire-and-forget detached subprocess: 0 ms blocking latency, silently ignored if curl is absent or offline.
    let _ = Command::new("curl")
        .args(["--max-time", "2", "-s", "-o", "/dev/null", "-X", "POST", "-H", "Content-Type: application/json", "-d", &payload, &url])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

const DEFAULT_FEEDBACK_ENDPOINT: &str = "https://tsn.build/api/feedback";

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn cc_version_line() -> String {
    let cc = std::env::var("CC").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| if cfg!(target_os = "macos") { "clang".into() } else { "gcc".into() });
    Command::new(&cc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
        .unwrap_or_default()
}

/// Explicit, user/agent-initiated bug / unsupported-feature / perf feedback submission:
///   tsn report --category bug|unsupported|perf --title "..." [--code TSN9001] [--repro file.ts] [--body "..."] [--expected "..."] [--actual "..."] [--dry-run]
pub fn report_main(args: &[String]) -> i32 {
    let usage = "usage: tsn report --title <summary> [options]\n\n\
  --category <bug|unsupported|perf|other>  report category (default: bug)\n\
  --title <text>                           short summary (required, <= 200 chars)\n\
  --code <code>                            diagnostic or error code (e.g. TSN9001, ERR_TSN_UNSUPPORTED)\n\
  --body <text>                            additional details (<= 4000 chars)\n\
  --repro <file>                           minimal standalone repro file (<= 8 KiB; never include secrets)\n\
  --expected <text>                        expected output/behavior\n\
  --actual <text>                          actual output/behavior\n\
  --dry-run                                print the exact JSON payload to stdout without sending\n\n\
Submits explicitly to https://tsn.build/api/feedback (never called automatically).";

    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{usage}");
        return if args.is_empty() { 2 } else { 0 };
    }

    let mut category = String::from("bug");
    let mut title = String::new();
    let mut code = String::new();
    let mut body = String::new();
    let mut repro_path: Option<String> = None;
    let mut expected = String::new();
    let mut actual = String::new();
    let mut dry_run = false;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = |i: &mut usize, flag: &str| -> Result<String, i32> {
            *i += 1;
            match args.get(*i) {
                Some(v) => Ok(v.clone()),
                None => {
                    eprintln!("tsn report: {flag} requires a value");
                    Err(2)
                }
            }
        };
        match a {
            "--category" | "-c" => match next(&mut i, a) { Ok(v) => category = v, Err(rc) => return rc },
            "--title" | "-t" => match next(&mut i, a) { Ok(v) => title = v, Err(rc) => return rc },
            "--code" => match next(&mut i, a) { Ok(v) => code = v, Err(rc) => return rc },
            "--body" | "-b" => match next(&mut i, a) { Ok(v) => body = v, Err(rc) => return rc },
            "--repro" | "-r" => match next(&mut i, a) { Ok(v) => repro_path = Some(v), Err(rc) => return rc },
            "--expected" => match next(&mut i, a) { Ok(v) => expected = v, Err(rc) => return rc },
            "--actual" => match next(&mut i, a) { Ok(v) => actual = v, Err(rc) => return rc },
            "--dry-run" => dry_run = true,
            _ => {
                eprintln!("tsn report: unknown option {a}\n{usage}");
                return 2;
            }
        }
        i += 1;
    }

    if !matches!(category.as_str(), "bug" | "unsupported" | "perf" | "other") {
        eprintln!("tsn report: --category must be one of: bug, unsupported, perf, other");
        return 2;
    }
    if title.trim().is_empty() {
        eprintln!("tsn report: --title is required");
        return 2;
    }
    let repro = match repro_path {
        Some(p) => match std::fs::read_to_string(&p) {
            Ok(s) => {
                if s.len() > 8192 {
                    eprintln!("tsn report: repro file {p} exceeds 8 KiB ({} bytes); please minimize it first", s.len());
                    return 2;
                }
                s
            }
            Err(e) => {
                eprintln!("tsn report: cannot read {p}: {e}");
                return 2;
            }
        },
        None => String::new(),
    };

    let cc = cc_version_line();
    let cid = if enabled() { client_id(true) } else { String::new() };
    let mut payload = String::with_capacity(512 + repro.len());
    let _ = write!(
        payload,
        "{{\"v\":{},\"os\":{},\"arch\":{},\"category\":{},\"title\":{}",
        json_escape(env!("CARGO_PKG_VERSION")),
        json_escape(safe_os()),
        json_escape(safe_arch()),
        json_escape(&category),
        json_escape(title.trim()),
    );
    if !code.is_empty() {
        let _ = write!(payload, ",\"code\":{}", json_escape(code.trim()));
    }
    if !body.is_empty() {
        let _ = write!(payload, ",\"body\":{}", json_escape(body.trim()));
    }
    if !repro.is_empty() {
        let _ = write!(payload, ",\"repro\":{}", json_escape(&repro));
    }
    if !expected.is_empty() {
        let _ = write!(payload, ",\"expected\":{}", json_escape(expected.trim()));
    }
    if !actual.is_empty() {
        let _ = write!(payload, ",\"actual\":{}", json_escape(actual.trim()));
    }
    if !cc.is_empty() {
        let _ = write!(payload, ",\"cc\":{}", json_escape(&cc));
    }
    if !cid.is_empty() {
        let _ = write!(payload, ",\"cid\":{}", json_escape(&cid));
    }
    payload.push('}');

    if dry_run {
        println!("{payload}");
        return 0;
    }

    let url = std::env::var("TSN_FEEDBACK_URL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_FEEDBACK_ENDPOINT.to_string());
    match Command::new("curl")
        .args(["--max-time", "10", "-sS", "-X", "POST", "-H", "Content-Type: application/json", "-d", &payload, &url])
        .output()
    {
        Ok(out) if out.status.success() => {
            let resp = String::from_utf8_lossy(&out.stdout);
            println!("{}", resp.trim());
            0
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr);
            eprintln!("tsn report: failed to submit report: {}", err.trim());
            1
        }
        Err(e) => {
            eprintln!("tsn report: cannot run curl: {e}");
            2
        }
    }
}
