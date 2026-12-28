//! Minimal Language Server Protocol (LSP) server (`kestrel lsp`).
//!
//! Speaks JSON-RPC 2.0 with `Content-Length` framing over stdin/stdout and
//! publishes live `textDocument/publishDiagnostics` whenever a `.ks` file is
//! opened or changed. Zero extra crate dependencies.

use std::io::{self, BufRead, BufReader, Write};

use crate::{check_phase, json_escape, Diag};

/// Check in-memory Kestrel source text and return a single `Diag` on error.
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
                "{{\"range\":{{\"start\":{{\"line\":{line},\"character\":{col}}},\"end\":{{\"line\":{line},\"character\":{}}}}},\"severity\":1,\"source\":\"kestrel\",\"message\":\"{}\"}}",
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

/// Process a single LSP message body, returning any JSON-RPC response/notification payloads.
pub fn handle_message(msg: &str) -> (Vec<String>, bool) {
    let method = extract_json_string(msg, "method").unwrap_or_default();
    let mut replies = Vec::new();
    let mut should_exit = false;

    match method.as_str() {
        "initialize" => {
            let id = extract_json_id(msg).unwrap_or_else(|| "null".to_string());
            let ver = env!("CARGO_PKG_VERSION");
            replies.push(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1}},\"serverInfo\":{{\"name\":\"kestrel-lsp\",\"version\":\"{ver}\"}}}}}}"
            ));
        }
        "textDocument/didOpen" | "textDocument/didChange" => {
            if let Some(uri) = extract_json_string(msg, "uri") {
                let text = extract_json_string(msg, "text").unwrap_or_default();
                let diag = check_source_text(&uri, &text);
                replies.push(format_publish_diagnostics(&uri, diag.as_ref()));
            }
        }
        "textDocument/didClose" => {
            if let Some(uri) = extract_json_string(msg, "uri") {
                replies.push(format_publish_diagnostics(&uri, None));
            }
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

/// Run the stdio LSP server loop until `exit` or EOF.
pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    while let Some(body) = read_message(&mut reader)? {
        let (replies, should_exit) = handle_message(&body);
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
        assert!(init_replies[0].contains("kestrel-lsp"));
        assert!(init_replies[0].contains("\"textDocumentSync\":1"));

        let (bad_replies, _) = handle_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a.ks","text":"fun main() { let x: int = \"oops\" }"}}}"#,
        );
        assert!(bad_replies[0].contains("publishDiagnostics"));
        assert!(bad_replies[0].contains("\"severity\":1"));

        let (ok_replies, _) = handle_message(
            r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///a.ks"},"contentChanges":[{"text":"fun main() { say(1) }"}]}}"#,
        );
        assert!(ok_replies[0].contains("\"diagnostics\":[]"));

        let (_, should_exit) = handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#);
        assert!(should_exit);
    }
}
