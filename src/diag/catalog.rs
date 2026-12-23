//! The diagnostic catalog: compiler message templates → stable code + English text (src/diag/catalog.tsv), and the per-code
//! documentation (docs/unsupported.md, one `## TSNxxxx — title` section per code, built into the binary for `tsn explain`).
//!
//! catalog.tsv: one template per line, `code<TAB>template<TAB>English`, where the template is the compiler's message text with every
//! format placeholder written `{}` (exactly what tools/diag-extract.py prints) and the English text uses `{}` for the same
//! placeholders in the same order, or `{0}`, `{1}`, … to reorder. Code `*` marks a context wrapper ("in function {}: {}"): the
//! diagnostic takes the code of the wrapped message. Code `-` marks a string that is not a diagnostic (kept so the coverage check
//! in tools/diag-extract.py --missing stays quiet). `\n` and `\t` are escaped.
//! A message is translated whole when it matches a template; each placeholder's text is itself translated when it matches one
//! (nested reasons), otherwise kept as is (names, types). A message no template matches keeps its code by keyword and its original
//! wording as a note: never dropped, never guessed.
use super::{Diag, Sev};
use std::sync::OnceLock;

const TSV: &str = include_str!("catalog.tsv");
const DOCS: &str = include_str!("../../docs/unsupported.md");

struct Tmpl {
    code: &'static str,
    /// literal pieces around the placeholders (len = placeholders + 1)
    pieces: Vec<String>,
    en: String,
}

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\t", "\t")
}

fn templates() -> &'static Vec<Tmpl> {
    static T: OnceLock<Vec<Tmpl>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v: Vec<Tmpl> = TSV
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| {
                let mut it = l.splitn(3, '\t');
                let (code, zh, en) = (it.next()?, it.next()?, it.next()?);
                let zh = unescape(zh);
                let pieces: Vec<String> = zh.split("{}").map(|s| s.to_string()).collect();
                // a template that is only placeholders would match anything
                if pieces.iter().all(|p| p.trim().is_empty()) {
                    return None;
                }
                Some(Tmpl { code, pieces, en: unescape(en) })
            })
            .collect();
        // most specific first: more literal text wins
        v.sort_by_key(|t| std::cmp::Reverse(t.pieces.iter().map(|p| p.chars().count()).sum::<usize>()));
        v
    })
}

/// Match `text` against the literal pieces; captures are non-empty-or-empty spans between them (leftmost-shortest with backtracking).
fn matches(pieces: &[String], text: &str) -> Option<Vec<String>> {
    if !text.starts_with(pieces[0].as_str()) {
        return None;
    }
    if pieces.len() == 1 {
        return (text == pieces[0]).then(Vec::new);
    }
    if !text.ends_with(pieces[pieces.len() - 1].as_str()) || text.len() < pieces[0].len() + pieces[pieces.len() - 1].len() {
        return None;
    }
    fn go(pieces: &[String], text: &str, out: &mut Vec<String>) -> bool {
        // pieces[0] already consumed; text is the rest
        if pieces.len() == 1 {
            return false;
        }
        let next = &pieces[1];
        if pieces.len() == 2 {
            // last piece: the capture is everything up to the suffix
            if text.len() >= next.len() && text.ends_with(next.as_str()) {
                out.push(text[..text.len() - next.len()].to_string());
                return true;
            }
            return false;
        }
        if next.is_empty() {
            // two placeholders in a row: try every split
            for (i, _) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
                out.push(text[..i].to_string());
                if go(&pieces[1..], &text[i..], out) {
                    return true;
                }
                out.pop();
            }
            return false;
        }
        let mut from = 0;
        while let Some(j) = text[from..].find(next.as_str()) {
            let at = from + j;
            out.push(text[..at].to_string());
            if go(&pieces[1..], &text[at + next.len()..], out) {
                return true;
            }
            out.pop();
            from = at + next[..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        }
        false
    }
    let mut out = Vec::new();
    go(pieces, &text[pieces[0].len()..], &mut out).then_some(out)
}

fn fill(en: &str, caps: &[String]) -> String {
    let mut o = String::new();
    let mut k = 0;
    let mut rest = en;
    while let Some(i) = rest.find('{') {
        o.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(j) = after.find('}')
            && (j == 0 || after[..j].chars().all(|c| c.is_ascii_digit()))
        {
            let idx = if j == 0 {
                k += 1;
                k - 1
            } else {
                after[..j].parse().unwrap_or(0)
            };
            o.push_str(caps.get(idx).map(|s| s.as_str()).unwrap_or(""));
            rest = &after[j + 1..];
        } else {
            o.push('{');
            rest = after;
        }
    }
    o.push_str(rest);
    o
}

/// Chinese punctuation in an untranslated piece (a list of names "a、b", a type text) → ASCII.
fn punct(s: &str) -> String {
    s.replace('、', ", ").replace('，', ", ").replace('：', ": ").replace('（', " (").replace('）', ")").replace(['“', '”'], "\"").replace('；', "; ")
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3000}'..='\u{303f}').contains(&c) || ('\u{ff00}'..='\u{ffef}').contains(&c))
}

/// Translate `text`: Some((code, English)) when a template matches it whole (depth-limited recursion into placeholders).
fn translate(text: &str, depth: usize) -> Option<(&'static str, String)> {
    if depth > 6 || text.is_empty() {
        return None;
    }
    let mut fallback = None;
    for t in templates() {
        // `-` entries are fragments (type names, labels): only ever part of another message
        if t.code == "-" && depth == 0 {
            continue;
        }
        let Some(caps) = matches(&t.pieces, text) else { continue };
        let mut inner_code = None;
        let caps: Vec<String> = caps
            .into_iter()
            .map(|c| {
                if !has_cjk(&c) {
                    return c;
                }
                match best(&c, depth + 1) {
                    Some((code, en)) => {
                        if inner_code.is_none() && code != "*" && code != "-" {
                            inner_code = Some(code);
                        }
                        en
                    }
                    None => punct(&c),
                }
            })
            .collect();
        let code = if t.code == "*" || t.code == "-" { inner_code.unwrap_or(t.code) } else { t.code };
        let en = fill(&t.en, &caps);
        // a match that leaves Chinese in a placeholder may have split the text wrongly (a long template swallowing a nested
        // message): keep looking for a clean one, fall back to the first
        if !has_cjk(&en) {
            return Some((code, en));
        }
        if fallback.is_none() {
            fallback = Some((code, en));
        }
    }
    fallback
}

/// The whole-message translation, or the "<context>：<reason>" one when that leaves no Chinese and the whole one does.
fn best(text: &str, depth: usize) -> Option<(&'static str, String)> {
    let whole = translate(text, depth);
    if whole.as_ref().is_some_and(|(_, en)| !has_cjk(en)) {
        return whole;
    }
    match translate_prefixed(text, depth) {
        Some(p) if !has_cjk(&p.1) || whole.is_none() => Some(p),
        _ => whole,
    }
}

/// "<context>：<reason>" where only the reason is a known template: translate the reason, keep the context.
fn translate_prefixed(text: &str, depth: usize) -> Option<(&'static str, String)> {
    let mut from = 0;
    let mut first = None;
    while let Some(i) = text[from..].find('：') {
        let at = from + i;
        let (head, tail) = (&text[..at], &text[at + '：'.len_utf8()..]);
        if let Some((code, en)) = translate(tail, depth + 1) {
            let head = translate(head, depth + 1).map(|x| x.1).unwrap_or_else(|| punct(head));
            let r = (code, format!("{head}: {en}"));
            if !has_cjk(&r.1) {
                return Some(r);
            }
            first.get_or_insert(r);
        }
        from = at + '：'.len_utf8();
    }
    first
}

/// The code of a message no template matches (by keyword; the original wording goes into a note).
fn fallback_code(text: &str) -> &'static str {
    if text == super::check::DECORATOR {
        "TSN2002"
    } else if text.contains("编译器内部错误") || text.contains("internal") {
        "TSN9001"
    } else if text.contains("没有替身") || text.contains("第三方包") {
        "TSN2060"
    } else {
        "TSN2099"
    }
}

/// A compiler message → Diag (code, English message, reason and help from the code's docs entry).
pub fn classify(text: &str) -> Diag {
    let (code, message, notes) = if !has_cjk(text) {
        // already English (newer messages, runtime-unsupported reasons written in English)
        (fallback_code(text), text.to_string(), vec![])
    } else {
        match best(text, 0) {
            Some((code, en)) if !has_cjk(&en) => (if code == "*" || code == "-" { "TSN2099" } else { code }, en, vec![]),
            Some((code, en)) => (if code == "*" || code == "-" { "TSN2099" } else { code }, en, vec![format!("original message: {text}")]),
            None => (fallback_code(text), "construct not supported by tsn yet (see the note for the compiler's own wording)".to_string(), vec![format!("original message: {text}")]),
        }
    };
    let (reason, help) = code_info(code).map(|(_, r, h)| (r, h)).unwrap_or((None, None));
    Diag { code: code.to_string(), sev: Sev::Error, span: None, message, reason, help, fix: vec![], notes, orig: None }
}

/// (title, reason, help) of a code from its docs entry: the `## TSNxxxx — title` heading and the `**Why:**` / `**Rewrite:**` lines.
pub fn code_info(code: &str) -> Option<(String, Option<String>, Option<String>)> {
    let e = doc_entry(code)?;
    let title = e.lines().next()?.split_once('—').map(|x| x.1.trim().to_string()).unwrap_or_default();
    let field = |k: &str| e.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
    Some((title, field("**Why:**"), field("**Rewrite:**")))
}

/// The docs/unsupported.md section of a code (from its `## CODE` heading up to the next `## ` heading).
pub fn doc_entry(code: &str) -> Option<String> {
    let head = format!("## {code} ");
    let start = DOCS.find(&head).or_else(|| DOCS.find(&format!("## {code}\n")))?;
    let rest = &DOCS[start..];
    let end = rest[3..].find("\n## ").map(|i| i + 4).unwrap_or(rest.len());
    Some(rest[..end].trim_end().to_string() + "\n")
}

/// Every documented code with its title (`tsn explain --list`).
pub fn list() -> Vec<(String, String)> {
    DOCS.lines()
        .filter_map(|l| l.strip_prefix("## TSN"))
        .map(|l| {
            let (c, t) = l.split_once(' ').unwrap_or((l, ""));
            (format!("TSN{c}"), t.trim_start_matches(['—', ' ']).to_string())
        })
        .collect()
}
