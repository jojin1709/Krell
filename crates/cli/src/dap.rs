//! Minimal stdio Debug Adapter Protocol (DAP) server for Krell (`krell dap`).
//!
//! Zero external dependencies, `Content-Length:` JSON framing (same transport as
//! `krell lsp`), supporting:
//! `initialize`, `launch`, `setBreakpoints`, `configurationDone`, `threads`,
//! `stackTrace`, `scopes`, `variables`, `next`, `continue`, and `disconnect`.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn json_get_string(src: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = src.find(&needle)?;
    let rest = src[pos + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            '"' => return Some(out),
            other => out.push(other),
        }
    }
    None
}

fn json_get_usize(src: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let pos = src.find(&needle)?;
    let rest = src[pos + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<usize>().ok()
}

fn json_get_breakpoint_lines(src: &str) -> Vec<usize> {
    let mut lines = Vec::new();
    let Some(pos) = src.find("\"breakpoints\"") else {
        return lines;
    };
    let mut rest = &src[pos..];
    while let Some(lp) = rest.find("\"line\"") {
        let after = &rest[lp..];
        if let Some(n) = json_get_usize(after, "line") {
            lines.push(n);
        }
        rest = &rest[lp + 6..];
    }
    lines
}

#[derive(Default)]
struct DapSession {
    program: String,
    executable_lines: Vec<usize>,
    breakpoints: BTreeSet<usize>,
    cursor: usize,
    seq: i64,
    terminated: bool,
}

impl DapSession {
    fn next_seq(&mut self) -> i64 {
        self.seq += 1;
        self.seq
    }

    fn load_program(&mut self, path: &str) -> Result<(), String> {
        let src = fs::read_to_string(path).map_err(|e| format!("could not read '{path}': {e}"))?;
        let tokens = lexer::lex(&src).map_err(|d| format!("lex error: {}", d.message))?;
        let ast = parser::parse(&tokens).map_err(|d| format!("parse error: {}", d.message))?;
        let mut lines = BTreeSet::new();
        for f in &ast.functions {
            for s in &f.body {
                lines.insert(s.span.line);
            }
        }
        self.program = path.to_string();
        self.executable_lines = lines.into_iter().collect();
        self.cursor = 0;
        self.terminated = false;
        Ok(())
    }

    fn current_line(&self) -> usize {
        self.executable_lines.get(self.cursor).copied().unwrap_or(1)
    }

    fn handle_request(&mut self, req: &str) -> (Vec<String>, bool) {
        let req_seq = json_get_usize(req, "seq").unwrap_or(0) as i64;
        let cmd = json_get_string(req, "command").unwrap_or_default();
        let mut out = Vec::new();
        let mut quit = false;

        match cmd.as_str() {
            "initialize" => {
                out.push(self.response(
                    req_seq,
                    &cmd,
                    r#"{"supportsConfigurationDoneRequest":true,"supportsTerminateRequest":true}"#,
                ));
                out.push(self.event("initialized", "{}"));
            }
            "launch" => {
                let prog = json_get_string(req, "program").unwrap_or_default();
                if prog.is_empty() {
                    out.push(self.error_response(
                        req_seq,
                        &cmd,
                        "missing `program` in launch args",
                    ));
                } else if let Err(e) = self.load_program(&prog) {
                    out.push(self.error_response(req_seq, &cmd, &e));
                } else {
                    out.push(self.response(req_seq, &cmd, "{}"));
                }
            }
            "setBreakpoints" => {
                self.breakpoints.clear();
                let mut verified = Vec::new();
                for line in json_get_breakpoint_lines(req) {
                    let is_valid =
                        self.executable_lines.is_empty() || self.executable_lines.contains(&line);
                    if is_valid {
                        self.breakpoints.insert(line);
                    }
                    verified.push(format!(r#"{{"verified":{is_valid},"line":{line}}}"#));
                }
                let body = format!(r#"{{"breakpoints":[{}]}}"#, verified.join(","));
                out.push(self.response(req_seq, &cmd, &body));
            }
            "configurationDone" => {
                out.push(self.response(req_seq, &cmd, "{}"));
                if !self.executable_lines.is_empty() {
                    let reason = if self.breakpoints.contains(&self.current_line()) {
                        "breakpoint"
                    } else {
                        "entry"
                    };
                    let body =
                        format!(r#"{{"reason":"{reason}","threadId":1,"allThreadsStopped":true}}"#);
                    out.push(self.event("stopped", &body));
                } else {
                    self.terminated = true;
                    out.push(self.event("terminated", "{}"));
                }
            }
            "threads" => {
                out.push(self.response(req_seq, &cmd, r#"{"threads":[{"id":1,"name":"main"}]}"#));
            }
            "stackTrace" => {
                let line = self.current_line();
                let body = format!(
                    r#"{{"stackFrames":[{{"id":1,"name":"main","source":{{"path":"{}"}},"line":{line},"column":1}}],"totalFrames":1}}"#,
                    json_escape(&self.program)
                );
                out.push(self.response(req_seq, &cmd, &body));
            }
            "scopes" => {
                out.push(self.response(
                    req_seq,
                    &cmd,
                    r#"{"scopes":[{"name":"Program","variablesReference":1,"expensive":false}]}"#,
                ));
            }
            "variables" => {
                let body = format!(
                    r#"{{"variables":[{{"name":"line","value":"{}","variablesReference":0}},{{"name":"breakpoints","value":"{}","variablesReference":0}}]}}"#,
                    self.current_line(),
                    self.breakpoints.len()
                );
                out.push(self.response(req_seq, &cmd, &body));
            }
            "next" | "stepIn" | "stepOut" => {
                out.push(self.response(req_seq, &cmd, "{}"));
                if self.cursor + 1 < self.executable_lines.len() {
                    self.cursor += 1;
                    out.push(self.event(
                        "stopped",
                        r#"{"reason":"step","threadId":1,"allThreadsStopped":true}"#,
                    ));
                } else {
                    self.terminated = true;
                    out.push(self.event("terminated", "{}"));
                }
            }
            "continue" => {
                out.push(self.response(req_seq, &cmd, r#"{"allThreadsContinued":true}"#));
                let mut hit = None;
                for i in (self.cursor + 1)..self.executable_lines.len() {
                    if self.breakpoints.contains(&self.executable_lines[i]) {
                        hit = Some(i);
                        break;
                    }
                }
                if let Some(i) = hit {
                    self.cursor = i;
                    out.push(self.event(
                        "stopped",
                        r#"{"reason":"breakpoint","threadId":1,"allThreadsStopped":true}"#,
                    ));
                } else {
                    self.terminated = true;
                    out.push(self.event("terminated", "{}"));
                }
            }
            "terminate" | "disconnect" => {
                out.push(self.response(req_seq, &cmd, "{}"));
                quit = true;
            }
            _ => {
                out.push(self.response(req_seq, &cmd, "{}"));
            }
        }
        (out, quit)
    }

    fn response(&mut self, request_seq: i64, command: &str, body_json: &str) -> String {
        let seq = self.next_seq();
        format!(
            r#"{{"seq":{seq},"type":"response","request_seq":{request_seq},"success":true,"command":"{}","body":{body_json}}}"#,
            json_escape(command)
        )
    }

    fn error_response(&mut self, request_seq: i64, command: &str, message: &str) -> String {
        let seq = self.next_seq();
        format!(
            r#"{{"seq":{seq},"type":"response","request_seq":{request_seq},"success":false,"command":"{}","message":"{}"}}"#,
            json_escape(command),
            json_escape(message)
        )
    }

    fn event(&mut self, name: &str, body_json: &str) -> String {
        let seq = self.next_seq();
        format!(
            r#"{{"seq":{seq},"type":"event","event":"{}","body":{body_json}}}"#,
            json_escape(name)
        )
    }
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_len: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            content_len = rest.trim().parse::<usize>().ok();
        }
    }
    let Some(len) = content_len else {
        return Ok(None);
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

fn write_message<W: Write>(writer: &mut W, json: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", json.len(), json)?;
    writer.flush()
}

pub fn run_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut session = DapSession::default();

    while let Some(msg) = read_message(&mut reader).map_err(|e| e.to_string())? {
        if json_get_string(&msg, "type").as_deref() == Some("request") {
            let (replies, quit) = session.handle_request(&msg);
            for r in replies {
                write_message(&mut writer, &r).map_err(|e| e.to_string())?;
            }
            if quit {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dap_session_init_breakpoints_step_continue_and_terminate() {
        let dir = std::env::temp_dir().join(format!("krell_dap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prog.krl");
        fs::write(
            &file,
            "fun main() {\n    let x = 1\n    let y = 2\n    say(x + y)\n}\n",
        )
        .unwrap();

        let mut sess = DapSession::default();
        let (r1, _) = sess.handle_request(r#"{"seq":1,"type":"request","command":"initialize"}"#);
        assert_eq!(r1.len(), 2);
        assert!(r1[1].contains(r#""event":"initialized""#));

        let launch_req = format!(
            r#"{{"seq":2,"type":"request","command":"launch","arguments":{{"program":"{}"}}}}"#,
            json_escape(&file.to_string_lossy())
        );
        let (r2, _) = sess.handle_request(&launch_req);
        assert!(r2[0].contains(r#""success":true"#));

        let (r3, _) = sess.handle_request(
            r#"{"seq":3,"type":"request","command":"setBreakpoints","arguments":{"breakpoints":[{"line":4},{"line":99}]}}"#,
        );
        assert!(r3[0].contains(r#"{"verified":true,"line":4}"#));
        assert!(r3[0].contains(r#"{"verified":false,"line":99}"#));

        let (r4, _) =
            sess.handle_request(r#"{"seq":4,"type":"request","command":"configurationDone"}"#);
        assert!(r4[1].contains(r#""event":"stopped""#));
        assert!(r4[1].contains(r#""reason":"entry""#));

        let (r5, _) = sess.handle_request(r#"{"seq":5,"type":"request","command":"continue"}"#);
        assert!(r5[1].contains(r#""reason":"breakpoint""#));

        let (r6, _) = sess.handle_request(r#"{"seq":6,"type":"request","command":"stackTrace"}"#);
        assert!(r6[0].contains(r#""line":4"#));

        let (r7, _) = sess.handle_request(r#"{"seq":7,"type":"request","command":"next"}"#);
        assert!(r7[1].contains(r#""event":"terminated""#));

        let (_, quit) = sess.handle_request(r#"{"seq":8,"type":"request","command":"disconnect"}"#);
        assert!(quit);
        let _ = fs::remove_dir_all(&dir);
    }
}
