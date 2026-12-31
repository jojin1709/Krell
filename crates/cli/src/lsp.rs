//! Minimal Language Server Protocol (LSP) server (`krell lsp`).
//!
//! Speaks JSON-RPC 2.0 with `Content-Length` framing over stdin/stdout and
//! provides live diagnostics, hover, go-to-definition, completion, and
//! document formatting (via `krell fmt`). Zero extra crate dependencies.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};

use crate::{check_phase, fmt, json_escape, Diag};

const KEYWORDS: &[&str] = &[
    "fun", "pub", "let", "var", "if", "else", "while", "for", "in", "struct", "extern", "return",
    "break", "continue", "fail", "try", "catch", "or", "import", "as", "true", "false",
];

const TYPES: &[&str] = &["int", "float", "bool", "string", "json", "map", "ptr"];

const BUILTINS: &[(&str, &str)] = &[
    ("say", "say(value) — print any value (cycle-safe)"),
    (
        "len",
        "len(x) -> int — length of string (chars), array, or map",
    ),
    ("push", "push(xs, value) — append value to array"),
    (
        "pop",
        "pop(xs) -> T — remove and return last element of array",
    ),
    (
        "remove_at",
        "remove_at(xs, i) -> T — remove and return element at index i",
    ),
    ("str", "str(x) -> string — convert int, float, or bool"),
    ("substr", "substr(s, start, count) -> string"),
    ("trim", "trim(s) -> string"),
    ("to_upper", "to_upper(s) -> string"),
    ("to_lower", "to_lower(s) -> string"),
    ("contains", "contains(s, sub) -> bool"),
    ("starts_with", "starts_with(s, prefix) -> bool"),
    ("ends_with", "ends_with(s, suffix) -> bool"),
    ("replace", "replace(s, from, to) -> string"),
    (
        "split",
        "split(s, sep) -> [string] ! — errors on empty separator",
    ),
    ("parse_int", "parse_int(s) -> int !"),
    ("parse_float", "parse_float(s) -> float !"),
    ("abs", "abs(x) -> int | float"),
    ("min", "min(a, b) -> int | float"),
    ("max", "max(a, b) -> int | float"),
    ("floor", "floor(x) -> float"),
    ("ceil", "ceil(x) -> float"),
    ("round", "round(x) -> float"),
    ("pow", "pow(base, exp) -> float"),
    ("sqrt", "sqrt(x) -> float — returns NaN for negative inputs"),
    ("to_float", "to_float(x) -> float"),
    ("to_int", "to_int(x) -> int !"),
    ("read_file", "read_file(path) -> string !"),
    ("write_file", "write_file(path, contents) -> !"),
    ("append_file", "append_file(path, contents) -> !"),
    ("file_exists", "file_exists(path) -> bool"),
    ("input", "input(prompt) -> string !"),
    ("json_parse", "json_parse(s) -> json !"),
    ("json_stringify", "json_stringify(v) -> string"),
    ("json_object", "json_object() -> json"),
    ("json_array", "json_array() -> json"),
    ("json_get", "json_get(obj, key) -> json !"),
    ("json_set", "json_set(obj, key, val) -> !"),
    ("json_push", "json_push(arr, val) -> !"),
    ("has", "has(m, key) -> bool"),
    ("remove", "remove(m, key) -> bool"),
    ("keys", "keys(m) -> [K]"),
    ("args", "args() -> [string]"),
    ("env", "env(name) -> string !"),
    ("time_ms", "time_ms() -> int"),
    ("sleep", "sleep(ms)"),
    ("list_dir", "list_dir(path) -> [string] !"),
    ("make_dir", "make_dir(path) -> !"),
    ("delete_file", "delete_file(path) -> !"),
    ("http_get", "http_get(url) -> string !"),
    ("http_post", "http_post(url, body) -> string !"),
    (
        "http_stream_open",
        "http_stream_open(method, url, body) -> int !",
    ),
    ("http_stream_next", "http_stream_next(handle) -> string !"),
    ("http_stream_close", "http_stream_close(handle)"),
    ("http_last_status", "http_last_status() -> int"),
    (
        "http_request_headers",
        "http_request_headers(method, url, body, headers) -> string !",
    ),
    ("http_serve", "http_serve(addr, body, max_requests) -> !"),
    ("tcp_listen", "tcp_listen(addr) -> int !"),
    ("tcp_accept", "tcp_accept(listener) -> int !"),
    ("tcp_read", "tcp_read(stream) -> string !"),
    ("tcp_write", "tcp_write(stream, data) -> !"),
    ("tcp_close", "tcp_close(handle)"),
    ("csv_parse", "csv_parse(text) -> [[string]]"),
    ("regex_match", "regex_match(pattern, text) -> bool"),
    (
        "regex_replace",
        "regex_replace(pattern, text, replacement) -> string",
    ),
    ("spawn", "spawn(worker) -> int"),
    ("join", "join(handle)"),
    ("join_timeout", "join_timeout(handle, timeout_ms) -> bool !"),
    ("scope", "scope(worker_or_lambda)"),
    ("race", "race(worker_a, worker_b) -> int"),
    ("mock_fs", "mock_fs(path, content)  // krell test only"),
    ("mock_http", "mock_http(url, response)  // krell test only"),
    ("mock_reset", "mock_reset()  // krell test only"),
    ("prop_seed", "prop_seed(seed)"),
    ("prop_int", "prop_int(min, max) -> int"),
    ("prop_float", "prop_float(min, max) -> float"),
    ("prop_bool", "prop_bool() -> bool"),
    ("prop_string", "prop_string(max_len) -> string"),
    (
        "prop_int_array",
        "prop_int_array(max_len, min, max) -> [int]",
    ),
    (
        "prop_check_int",
        "prop_check_int(name, cases, min, max, pred) -> bool",
    ),
    ("collect_cycles", "collect_cycles() -> int"),
    ("gc_stats", "gc_stats() -> map[string, int]"),
    ("sha256", "sha256(text: string) -> string"),
    (
        "hmac_sha256",
        "hmac_sha256(key: string, msg: string) -> string",
    ),
    ("base64_encode", "base64_encode(text: string) -> string"),
    (
        "base64_decode",
        "base64_decode(encoded: string) -> string !",
    ),
    (
        "format_time_iso",
        "format_time_iso(epoch_ms: int) -> string",
    ),
];

/// In-memory document state for the LSP session.
#[derive(Default)]
pub struct LspState {
    docs: HashMap<String, String>,
    cache: crate::cache::MemCheckCache,
}

/// Convert a `file://` URI into a local `PathBuf` when possible.
fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let stripped = uri.strip_prefix("file://")?;
    #[cfg(windows)]
    let normalized = stripped.strip_prefix('/').unwrap_or(stripped);
    #[cfg(not(windows))]
    let normalized = stripped;
    Some(std::path::PathBuf::from(normalized))
}

/// Check in-memory Krell source text and return a single `Diag` on error.
fn check_source_text(path: &str, source: &str) -> Option<Diag> {
    let tokens = match lexer::lex(source) {
        Ok(t) => t,
        Err(d) => {
            return Some(Diag {
                file: path.to_string(),
                line: d.line,
                col: d.col,
                message: d.message,
                help: d.help,
            });
        }
    };
    let program = match parser::parse(&tokens) {
        Ok(p) => p,
        Err(d) => {
            return Some(Diag {
                file: path.to_string(),
                line: d.line,
                col: d.col,
                message: d.message,
                help: d.help,
            });
        }
    };
    check_phase(path, &program).err()
}

/// Extract a JSON string value for `"key":"..."` (handling basic escapes).
fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let mut chars = rest[colon + 1..].trim_start().chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let mut hex = String::new();
                    for _ in 0..4 {
                        if let Some(h) = chars.next() {
                            hex.push(h);
                        }
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                }
                Some(other) => out.push(other),
                None => break,
            }
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

/// Extract a numeric JSON field inside the object (e.g. `"line": 3`).
fn extract_json_usize(json: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let val = rest[colon + 1..].trim_start();
    let end = val.find(|c: char| !c.is_ascii_digit()).unwrap_or(val.len());
    if end == 0 {
        None
    } else {
        val[..end].parse::<usize>().ok()
    }
}

/// Extract the raw JSON token for a numeric `"id": 1` or string `"id": "abc"`.
fn extract_json_id(json: &str) -> Option<String> {
    let needle = "\"id\"";
    let idx = json.find(needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let val = rest[colon + 1..].trim_start();
    if val.starts_with('"') {
        extract_json_string(json, "id").map(|s| format!("\"{}\"", json_escape(&s)))
    } else {
        let end = val
            .find(|c: char| !c.is_ascii_digit() && c != '-')
            .unwrap_or(val.len());
        if end == 0 {
            None
        } else {
            Some(val[..end].to_string())
        }
    }
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn word_at(text: &str, line_idx: usize, col_idx: usize) -> Option<String> {
    let line = text.lines().nth(line_idx)?;
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut pos = col_idx.min(chars.len() - 1);
    if !is_ident_char(chars[pos]) && col_idx > 0 && is_ident_char(chars[col_idx - 1]) {
        pos = col_idx - 1;
    }
    if !is_ident_char(chars[pos]) {
        return None;
    }
    let mut start = pos;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = pos + 1;
    while end < chars.len() && is_ident_char(chars[end]) {
        end += 1;
    }
    Some(chars[start..end].iter().collect())
}

fn prefix_at(text: &str, line_idx: usize, col_idx: usize) -> String {
    let Some(line) = text.lines().nth(line_idx) else {
        return String::new();
    };
    let chars: Vec<char> = line.chars().collect();
    let end = col_idx.min(chars.len());
    let mut start = end;
    while start > 0 && (is_ident_char(chars[start - 1]) || chars[start - 1] == '@') {
        start -= 1;
    }
    chars[start..end].iter().collect()
}

struct SymbolDecl {
    name: String,
    kind: &'static str, // "fun" or "struct"
    line: usize,
    col: usize,
    signature: String,
}

fn collect_symbols(text: &str) -> Vec<SymbolDecl> {
    let mut out = Vec::new();
    for (line_idx, raw) in text.lines().enumerate() {
        let trimmed = raw.trim_start();
        let leading = raw.len() - trimmed.len();
        let after_pub = trimmed.strip_prefix("pub ").unwrap_or(trimmed);
        let pub_offset = leading + (trimmed.len() - after_pub.len());
        let (kind, rest, kw_len) = if let Some(r) = after_pub.strip_prefix("fun ") {
            ("fun", r, 4)
        } else if let Some(r) = after_pub.strip_prefix("struct ") {
            ("struct", r, 7)
        } else if let Some(r) = after_pub.strip_prefix("enum ") {
            ("enum", r, 5)
        } else {
            continue;
        };
        let name: String = rest.chars().take_while(|&c| is_ident_char(c)).collect();
        if name.is_empty() {
            continue;
        }
        let sig = trimmed.trim_end_matches('{').trim().to_string();
        out.push(SymbolDecl {
            name,
            kind,
            line: line_idx,
            col: pub_offset + kw_len,
            signature: sig,
        });
    }
    out
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            if let Ok(len) = rest.trim().parse::<usize>() {
                content_length = Some(len);
            }
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn write_message<W: Write>(writer: &mut W, body: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn format_publish_diagnostics(uri: &str, diag: Option<&Diag>) -> String {
    let items = match diag {
        None => String::new(),
        Some(d) => {
            let line = d.line.saturating_sub(1);
            let col = d.col.saturating_sub(1);
            let msg = format!("{} (hint: {})", d.message, d.help);
            format!(
                "{{\"range\":{{\"start\":{{\"line\":{line},\"character\":{col}}},\"end\":{{\"line\":{line},\"character\":{}}}}},\"severity\":1,\"source\":\"krell\",\"message\":\"{}\"}}",
                col + 1,
                json_escape(&msg)
            )
        }
    };
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{items}]}}}}",
        json_escape(uri)
    )
}

fn handle_hover(id: &str, text: &str, line: usize, col: usize) -> String {
    let Some(word) = word_at(text, line, col) else {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}");
    };
    let info = collect_symbols(text)
        .into_iter()
        .find(|s| s.name == word)
        .map(|s| format!("```krell\n{}\n```", s.signature))
        .or_else(|| {
            BUILTINS
                .iter()
                .find(|(name, _)| *name == word)
                .map(|(_, doc)| format!("**builtin** — `{doc}`"))
        });

    match info {
        Some(md) => format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"{}\"}}}}}}",
            json_escape(&md)
        ),
        None => format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}"),
    }
}

fn path_to_uri(path: &std::path::Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

fn find_import_alias(text: &str, alias: &str) -> Option<String> {
    if let Ok(tokens) = lexer::lex(text) {
        if let Ok(ast) = parser::parse(&tokens) {
            for imp in ast.imports {
                if imp.alias == alias {
                    return Some(imp.path);
                }
            }
        }
    }
    None
}

fn qualified_word_at(text: &str, line_idx: usize, col_idx: usize) -> Option<(String, String)> {
    let line = text.lines().nth(line_idx)?;
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut pos = col_idx.min(chars.len() - 1);
    if !is_ident_char(chars[pos]) && col_idx > 0 && is_ident_char(chars[col_idx - 1]) {
        pos = col_idx - 1;
    }
    if !is_ident_char(chars[pos]) {
        return None;
    }
    let mut start = pos;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = pos;
    while end + 1 < chars.len() && is_ident_char(chars[end + 1]) {
        end += 1;
    }
    if start >= 2 && chars[start - 1] == '.' && is_ident_char(chars[start - 2]) {
        let mut astart = start - 2;
        while astart > 0 && is_ident_char(chars[astart - 1]) {
            astart -= 1;
        }
        let alias: String = chars[astart..start - 1].iter().collect();
        let member: String = chars[start..=end].iter().collect();
        return Some((alias, member));
    }
    None
}

fn handle_definition(id: &str, uri: &str, text: &str, line: usize, col: usize) -> String {
    // 1. Cross-module go-to-definition (`m.foo` -> imported file).
    if let Some((alias, member)) = qualified_word_at(text, line, col) {
        if let (Some(imp_path), Some(doc_path)) =
            (find_import_alias(text, &alias), uri_to_path(uri))
        {
            let base_dir = doc_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            let mut candidate = base_dir.join(&imp_path);
            if !candidate.exists() {
                if let Some(dep) = crate::manifest::resolve_dependency_entry(&imp_path, base_dir) {
                    candidate = dep;
                }
            }
            if let Ok(mod_src) = std::fs::read_to_string(&candidate) {
                if let Some(sym) = collect_symbols(&mod_src)
                    .into_iter()
                    .find(|s| s.name == member)
                {
                    let target_uri = path_to_uri(&candidate);
                    let end_col = sym.col + sym.name.len();
                    return format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{end_col}}}}}}}}}",
                        json_escape(&target_uri),
                        sym.line,
                        sym.col,
                        sym.line,
                    );
                }
            }
        }
    }

    // 2. Local symbol go-to-definition.
    let Some(word) = word_at(text, line, col) else {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}");
    };
    let Some(sym) = collect_symbols(text).into_iter().find(|s| s.name == word) else {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}");
    };
    let end_col = sym.col + sym.name.len();
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"uri\":\"{}\",\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{end_col}}}}}}}}}",
        json_escape(uri),
        sym.line,
        sym.col,
        sym.line,
    )
}

fn handle_document_symbols(id: &str, text: &str) -> String {
    let mut items = Vec::new();
    for sym in collect_symbols(text) {
        let kind = match sym.kind {
            "struct" => 23,
            "enum" => 10,
            _ => 12,
        };
        let end_col = sym.col + sym.name.len();
        items.push(format!(
            "{{\"name\":\"{}\",\"kind\":{kind},\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{end_col}}}}},\"selectionRange\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{end_col}}}}}}}",
            json_escape(&sym.name),
            sym.line,
            sym.col,
            sym.line,
            sym.line,
            sym.col,
            sym.line,
        ));
    }
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[{}]}}",
        items.join(",")
    )
}

fn handle_signature_help(id: &str, text: &str, line: usize, col: usize) -> String {
    let Some(raw) = text.lines().nth(line) else {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}");
    };
    let prefix: String = raw.chars().take(col).collect();
    let Some(open_pos) = prefix.rfind('(') else {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}");
    };
    let active_param = prefix[open_pos + 1..].chars().filter(|&c| c == ',').count();
    let before = prefix[..open_pos].trim_end();
    let fn_name: String = before
        .chars()
        .rev()
        .take_while(|&c| is_ident_char(c))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if fn_name.is_empty() {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}");
    }
    let sig = collect_symbols(text)
        .into_iter()
        .find(|s| s.name == fn_name && s.kind == "fun")
        .map(|s| s.signature)
        .or_else(|| {
            BUILTINS
                .iter()
                .find(|(n, _)| *n == fn_name)
                .map(|(_, doc)| (*doc).to_string())
        });
    match sig {
        Some(label) => format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"signatures\":[{{\"label\":\"{}\"}}],\"activeSignature\":0,\"activeParameter\":{active_param}}}}}",
            json_escape(&label)
        ),
        None => format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}"),
    }
}

fn infer_simple_hint(rhs: &str) -> Option<&'static str> {
    let r = rhs.trim();
    if r.starts_with('"') || r.starts_with("f\"") {
        Some(": string")
    } else if r == "true" || r == "false" {
        Some(": bool")
    } else if r.starts_with('[') {
        Some(": array")
    } else if r.starts_with('{') {
        Some(": map")
    } else if r.parse::<i64>().is_ok() {
        Some(": int")
    } else if r.parse::<f64>().is_ok() {
        Some(": float")
    } else {
        None
    }
}

fn handle_inlay_hints(id: &str, text: &str) -> String {
    let mut hints = Vec::new();
    for (line_idx, raw) in text.lines().enumerate() {
        let trimmed = raw.trim_start();
        let leading = raw.len() - trimmed.len();
        let (kw_len, rest) = if let Some(r) = trimmed.strip_prefix("let ") {
            (4, r)
        } else if let Some(r) = trimmed.strip_prefix("var ") {
            (4, r)
        } else {
            continue;
        };
        let Some((lhs, rhs)) = rest.split_once('=') else {
            continue;
        };
        let lhs_trim = lhs.trim();
        // Skip bindings that already have an explicit `: Type` annotation.
        if lhs_trim.contains(':') || lhs_trim.is_empty() || !lhs_trim.chars().all(is_ident_char) {
            continue;
        }
        if let Some(label) = infer_simple_hint(rhs) {
            let col = leading + kw_len + lhs_trim.len();
            hints.push(format!(
                "{{\"position\":{{\"line\":{line_idx},\"character\":{col}}},\"label\":\"{label}\",\"kind\":1}}"
            ));
        }
    }
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[{}]}}",
        hints.join(",")
    )
}

fn handle_code_action(id: &str, uri: &str, text: &str, line: usize, msg: &str) -> String {
    let mut actions = Vec::new();
    if let Some(raw) = text.lines().nth(line) {
        if msg.contains("fallible") || msg.contains("unhandled") {
            let trimmed = raw.trim_start();
            let leading = raw.len() - trimmed.len();
            let new_text = if let Some((lhs, rhs)) = trimmed.split_once('=') {
                format!("{}= try {}", lhs, rhs.trim_start())
            } else {
                format!("try {trimmed}")
            };
            actions.push(format!(
                "{{\"title\":\"Wrap with `try`\",\"kind\":\"quickfix\",\"edit\":{{\"changes\":{{\"{}\":[{{\"range\":{{\"start\":{{\"line\":{line},\"character\":{leading}}},\"end\":{{\"line\":{line},\"character\":{}}}}},\"newText\":\"{}\"}}]}}}}}}",
                json_escape(uri),
                raw.len(),
                json_escape(&new_text),
            ));
        }
        if msg.contains("immutable") {
            actions.push(format!(
                "{{\"title\":\"Change `let` to `var`\",\"kind\":\"quickfix\",\"edit\":{{\"changes\":{{\"{}\":[{{\"range\":{{\"start\":{{\"line\":{line},\"character\":0}},\"end\":{{\"line\":{line},\"character\":{}}}}},\"newText\":\"{}\"}}]}}}}}}",
                json_escape(uri),
                raw.len(),
                json_escape(&raw.replacen("let ", "var ", 1)),
            ));
        }
        if msg.contains("private") || msg.contains("not pub") {
            actions.push(format!(
                "{{\"title\":\"Make declaration `pub`\",\"kind\":\"quickfix\",\"edit\":{{\"changes\":{{\"{}\":[{{\"range\":{{\"start\":{{\"line\":{line},\"character\":0}},\"end\":{{\"line\":{line},\"character\":{}}}}},\"newText\":\"{}\"}}]}}}}}}",
                json_escape(uri),
                raw.len(),
                json_escape(&format!("pub {}", raw.trim_start())),
            ));
        }
    }
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[{}]}}",
        actions.join(",")
    )
}

fn handle_completion(id: &str, text: &str, line: usize, col: usize) -> String {
    let prefix = prefix_at(text, line, col);
    let mut items = Vec::new();
    let matches_prefix = |label: &str| prefix.is_empty() || label.starts_with(&prefix);

    for sym in collect_symbols(text) {
        if matches_prefix(&sym.name) {
            let kind = if sym.kind == "struct" { 22 } else { 3 };
            items.push(format!(
                "{{\"label\":\"{}\",\"kind\":{kind},\"detail\":\"{}\"}}",
                json_escape(&sym.name),
                json_escape(&sym.signature)
            ));
        }
    }
    for (name, doc) in BUILTINS {
        if matches_prefix(name) {
            items.push(format!(
                "{{\"label\":\"{name}\",\"kind\":3,\"detail\":\"{}\"}}",
                json_escape(doc)
            ));
        }
    }
    for kw in KEYWORDS {
        if matches_prefix(kw) {
            items.push(format!("{{\"label\":\"{kw}\",\"kind\":14}}"));
        }
    }
    for ty in TYPES {
        if matches_prefix(ty) {
            items.push(format!("{{\"label\":\"{ty}\",\"kind\":25}}"));
        }
    }
    for (ann, doc) in [
        ("@derive", "@derive(json)"),
        ("@limit", "@limit(memory: 64MB, steps: 1_000_000)"),
        (
            "@allow",
            "@allow(fs.read: \"data/\", fs.write: false, net: false)",
        ),
    ] {
        if matches_prefix(ann) {
            items.push(format!(
                "{{\"label\":\"{ann}\",\"kind\":14,\"detail\":\"{}\"}}",
                json_escape(doc)
            ));
        }
    }

    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"isIncomplete\":false,\"items\":[{}]}}}}",
        items.join(",")
    )
}

fn handle_formatting(id: &str, text: &str) -> String {
    let formatted = fmt::format_source(text);
    if formatted == text {
        return format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[]}}");
    }
    let end_line = text.lines().count();
    let end_char = text.lines().last().map(|l| l.len()).unwrap_or(0);
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{end_line},\"character\":{end_char}}}}},\"newText\":\"{}\"}}]}}",
        json_escape(&formatted)
    )
}

impl LspState {
    /// Process a single LSP message body, returning any JSON-RPC response/notification payloads.
    pub fn handle_message(&mut self, msg: &str) -> (Vec<String>, bool) {
        let method = extract_json_string(msg, "method").unwrap_or_default();
        let mut replies = Vec::new();
        let mut should_exit = false;

        match method.as_str() {
            "initialize" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let ver = env!("CARGO_PKG_VERSION");
                replies.push(format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"hoverProvider\":true,\"definitionProvider\":true,\"documentSymbolProvider\":true,\"signatureHelpProvider\":{{\"triggerCharacters\":[\"(\",\",\"]}},\"inlayHintProvider\":true,\"codeActionProvider\":true,\"completionProvider\":{{\"triggerCharacters\":[\".\",\"@\"]}},\"documentFormattingProvider\":true}},\"serverInfo\":{{\"name\":\"krell-lsp\",\"version\":\"{ver}\"}}}}}}"
                ));
            }
            "textDocument/didOpen" | "textDocument/didChange" => {
                if let Some(uri) = extract_json_string(msg, "uri") {
                    let text = extract_json_string(msg, "text").unwrap_or_default();
                    let cache_key = if let Some(p) = uri_to_path(&uri) {
                        let mut overrides = HashMap::new();
                        for (doc_uri, doc_text) in &self.docs {
                            if let Some(dp) = uri_to_path(doc_uri) {
                                let canon = std::fs::canonicalize(&dp).unwrap_or(dp);
                                overrides.insert(canon, doc_text.clone());
                            }
                        }
                        let mut visiting = std::collections::HashSet::new();
                        crate::cache::compute_module_key(&p, &text, &overrides, &mut visiting)
                    } else {
                        Some(crate::cache::hash_bytes_hex(&[
                            env!("CARGO_PKG_VERSION").as_bytes(),
                            uri.as_bytes(),
                            text.as_bytes(),
                        ]))
                    };
                    let diag = if let Some(ref key) = cache_key {
                        if let Some(hit) = self.cache.get(&uri, key) {
                            hit
                        } else {
                            let d = check_source_text(&uri, &text);
                            self.cache.insert(uri.clone(), key.clone(), d.clone());
                            d
                        }
                    } else {
                        self.cache.invalidate(&uri);
                        check_source_text(&uri, &text)
                    };
                    self.docs.insert(uri.clone(), text);
                    replies.push(format_publish_diagnostics(&uri, diag.as_ref()));
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = extract_json_string(msg, "uri") {
                    self.docs.remove(&uri);
                    self.cache.invalidate(&uri);
                    replies.push(format_publish_diagnostics(&uri, None));
                }
            }
            "textDocument/hover" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let line = extract_json_usize(msg, "line").unwrap_or(0);
                let col = extract_json_usize(msg, "character").unwrap_or(0);
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_hover(&id, text, line, col));
            }
            "textDocument/definition" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let line = extract_json_usize(msg, "line").unwrap_or(0);
                let col = extract_json_usize(msg, "character").unwrap_or(0);
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_definition(&id, &uri, text, line, col));
            }
            "textDocument/completion" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let line = extract_json_usize(msg, "line").unwrap_or(0);
                let col = extract_json_usize(msg, "character").unwrap_or(0);
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_completion(&id, text, line, col));
            }
            "textDocument/formatting" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_formatting(&id, text));
            }
            "textDocument/documentSymbol" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_document_symbols(&id, text));
            }
            "textDocument/signatureHelp" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let line = extract_json_usize(msg, "line").unwrap_or(0);
                let col = extract_json_usize(msg, "character").unwrap_or(0);
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_signature_help(&id, text, line, col));
            }
            "textDocument/inlayHint" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_inlay_hints(&id, text));
            }
            "textDocument/codeAction" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                let uri = extract_json_string(msg, "uri").unwrap_or_default();
                let line = extract_json_usize(msg, "line").unwrap_or(0);
                let diag_msg = extract_json_string(msg, "message").unwrap_or_default();
                let text = self.docs.get(&uri).map(String::as_str).unwrap_or("");
                replies.push(handle_code_action(&id, &uri, text, line, &diag_msg));
            }
            "shutdown" => {
                let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
                replies.push(format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}"
                ));
            }
            "exit" => {
                should_exit = true;
            }
            _ => {}
        }
        (replies, should_exit)
    }
}

/// Process a single stateless LSP message body (retained for direct callers/tests).
#[cfg(test)]
pub fn handle_message(msg: &str) -> (Vec<String>, bool) {
    LspState::default().handle_message(msg)
}

/// Run the stdio LSP server loop until `exit` or EOF.
pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut state = LspState::default();

    while let Some(body) = read_message(&mut reader)? {
        let (replies, should_exit) = state.handle_message(&body);
        for reply in replies {
            write_message(&mut writer, &reply)?;
        }
        if should_exit {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsp_initialize_and_diagnostics() {
        let (init_replies, exit) =
            handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        assert!(!exit);
        assert!(init_replies[0].contains("krell-lsp"));
        assert!(init_replies[0].contains("\"textDocumentSync\":1"));
        assert!(init_replies[0].contains("\"hoverProvider\":true"));
        assert!(init_replies[0].contains("\"definitionProvider\":true"));
        assert!(init_replies[0].contains("\"completionProvider\""));
        assert!(init_replies[0].contains("\"documentFormattingProvider\":true"));

        let (bad_replies, _) = handle_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a.krl","text":"fun main() { let x: int = \"oops\" }"}}}"#,
        );
        assert!(bad_replies[0].contains("publishDiagnostics"));
        assert!(bad_replies[0].contains("\"severity\":1"));

        let (ok_replies, _) = handle_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///a.krl"},"contentChanges":[{"text":"fun main() { say(1) }"}]}}"#,
        );
        assert!(ok_replies[0].contains("\"diagnostics\":[]"));

        let (_, should_exit) = handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#);
        assert!(should_exit);
    }

    #[test]
    fn lsp_hover_definition_completion_and_formatting() {
        let mut state = LspState::default();
        let src = "fun greet(name: string) -> string {\nreturn \"hi \" + name\n}\nfun main() {\nsay(greet(\"Ada\"))\n}\n";
        let open = format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///b.krl","text":"{}"}}}}}}"#,
            json_escape(src)
        );
        state.handle_message(&open);

        let (hover, _) = state.handle_message(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///b.krl"},"position":{"line":4,"character":5}}}"#,
        );
        assert!(hover[0].contains("fun greet(name: string) -> string"));

        let (hover_builtin, _) = state.handle_message(
            r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///b.krl"},"position":{"line":4,"character":1}}}"#,
        );
        assert!(hover_builtin[0].contains("builtin"));

        let (def, _) = state.handle_message(
            r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///b.krl"},"position":{"line":4,"character":5}}}"#,
        );
        assert!(def[0].contains("\"line\":0"));
        assert!(def[0].contains("\"character\":4"));

        let (comp, _) = state.handle_message(
            r#"{"jsonrpc":"2.0","id":5,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///b.krl"},"position":{"line":4,"character":6}}}"#,
        );
        assert!(comp[0].contains("\"label\":\"greet\""));

        let (fmt_reply, _) = state.handle_message(
            r#"{"jsonrpc":"2.0","id":6,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///b.krl"}}}"#,
        );
        assert!(fmt_reply[0].contains("    return"));
    }

    #[test]
    fn lsp_cache_invalidates_on_edit_and_close() {
        let mut state = LspState::default();
        let bad = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///c.krl","text":"fun main() { say(nope) }"}}}"#;
        let (r1, _) = state.handle_message(bad);
        assert!(r1[0].contains("unknown") || r1[0].contains("nope"));

        let fixed = r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///c.krl"},"contentChanges":[{"text":"fun main() { say(1) }"}]}}"#;
        let (r2, _) = state.handle_message(fixed);
        assert!(r2[0].contains("\"diagnostics\":[]"), "got: {}", r2[0]);

        let close = r#"{"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":"file:///c.krl"}}}"#;
        let (r3, _) = state.handle_message(close);
        assert!(r3[0].contains("\"diagnostics\":[]"), "got: {}", r3[0]);
        assert!(!state.docs.contains_key("file:///c.krl"));
    }

    #[test]
    fn lsp_v3_cross_module_def_symbols_sighelp_inlay_and_quickfixes() {
        let dir = std::env::temp_dir().join(format!("krell_lsp_v3_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.krl");
        std::fs::write(&helper, "pub fun triple(x: int) -> int { return x * 3 }\n").unwrap();
        let main_file = dir.join("main.krl");
        let main_src =
            "import \"helper.krl\" as h\nfun main() {\n    let n = 7\n    say(h.triple(n))\n}\n";
        std::fs::write(&main_file, main_src).unwrap();
        let main_uri = path_to_uri(&main_file);

        let mut state = LspState::default();
        let open = format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{}","text":"{}"}}}}}}"#,
            json_escape(&main_uri),
            json_escape(main_src)
        );
        state.handle_message(&open);

        // Cross-module go-to-definition: `h.triple` jumps into `helper.krl`.
        let def_req = format!(
            r#"{{"jsonrpc":"2.0","id":10,"method":"textDocument/definition","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":3,"character":11}}}}}}"#,
            json_escape(&main_uri)
        );
        let (def_rep, _) = state.handle_message(&def_req);
        assert!(def_rep[0].contains("helper.krl"), "got: {}", def_rep[0]);

        // Document outline symbols.
        let sym_req = format!(
            r#"{{"jsonrpc":"2.0","id":11,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{}"}}}}}}"#,
            json_escape(&main_uri)
        );
        let (sym_rep, _) = state.handle_message(&sym_req);
        assert!(
            sym_rep[0].contains("\"name\":\"main\""),
            "got: {}",
            sym_rep[0]
        );

        // Signature help (`say(...)`).
        let sig_req = format!(
            r#"{{"jsonrpc":"2.0","id":12,"method":"textDocument/signatureHelp","params":{{"textDocument":{{"uri":"{}"}},"position":{{"line":3,"character":15}}}}}}"#,
            json_escape(&main_uri)
        );
        let (sig_rep, _) = state.handle_message(&sig_req);
        assert!(sig_rep[0].contains("say(value)"), "got: {}", sig_rep[0]);

        // Inlay hints (`let n = 7` -> `: int`).
        let hint_req = format!(
            r#"{{"jsonrpc":"2.0","id":13,"method":"textDocument/inlayHint","params":{{"textDocument":{{"uri":"{}"}}}}}}"#,
            json_escape(&main_uri)
        );
        let (hint_rep, _) = state.handle_message(&hint_req);
        assert!(hint_rep[0].contains(": int"), "got: {}", hint_rep[0]);

        // Quick fix: immutable -> `let` to `var`.
        let act_req = format!(
            r#"{{"jsonrpc":"2.0","id":14,"method":"textDocument/codeAction","params":{{"textDocument":{{"uri":"{}"}},"range":{{"start":{{"line":2,"character":4}}}},"context":{{"diagnostics":[{{"message":"cannot assign to immutable variable 'n'"}}]}}}}}}"#,
            json_escape(&main_uri)
        );
        let (act_rep, _) = state.handle_message(&act_req);
        assert!(
            act_rep[0].contains("Change `let` to `var`"),
            "got: {}",
            act_rep[0]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
