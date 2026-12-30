//! Minimal zero-dependency WebAssembly diagnostics module for Krell.
//!
//! Exports `krell_alloc`, `krell_dealloc`, and `krell_check(ptr, len) -> u64`
//! (packing `(result_ptr << 32) | result_len`). The result is UTF-8 JSON:
//! `{"ok":true}` or `{"ok":false,"line":N,"col":M,"message":"...","hint":"..."}`.

mod eval;

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_err_json(line: usize, col: usize, message: &str, hint: &str) -> String {
    format!(
        "{{\"ok\":false,\"line\":{},\"col\":{},\"message\":{},\"hint\":{}}}",
        line,
        col,
        json_escape(message),
        json_escape(hint)
    )
}

/// Run lexer, parser, and type checker on Krell source and return JSON diagnostics.
pub fn check_source(src: &str) -> String {
    let tokens = match lexer::lex(src) {
        Ok(t) => t,
        Err(e) => {
            return format_err_json(
                e.line,
                e.col,
                &e.message,
                "Check the syntax near this token.",
            );
        }
    };
    let program = match parser::parse(&tokens) {
        Ok(p) => p,
        Err(e) => {
            return format_err_json(e.line, e.col, &e.message, &e.help);
        }
    };
    match types::check(&program) {
        Ok(()) => "{\"ok\":true}".to_string(),
        Err(e) => format_err_json(e.line, e.col, &e.message, &e.help),
    }
}

/// Lex, parse, type-check, and run Krell source in the browser evaluator.
pub fn run_source(src: &str) -> String {
    let tokens = match lexer::lex(src) {
        Ok(t) => t,
        Err(e) => {
            return format_err_json(
                e.line,
                e.col,
                &e.message,
                "Check the syntax near this token.",
            );
        }
    };
    let program = match parser::parse(&tokens) {
        Ok(p) => p,
        Err(e) => {
            return format_err_json(e.line, e.col, &e.message, &e.help);
        }
    };
    if let Err(e) = types::check(&program) {
        return format_err_json(e.line, e.col, &e.message, &e.help);
    }
    match eval::run_program(&program) {
        Ok(output) => format!("{{\"ok\":true,\"output\":{}}}", json_escape(&output)),
        Err(e) => format_err_json(e.line, e.col, &e.message, &e.hint),
    }
}

/// Allocate `size` bytes inside WASM linear memory.
#[no_mangle]
pub extern "C" fn krell_alloc(size: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(size.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Free `size` bytes previously allocated with `krell_alloc`.
///
/// # Safety
/// `ptr` must have been returned by `krell_alloc(size)`.
#[no_mangle]
pub unsafe extern "C" fn krell_dealloc(ptr: *mut u8, size: usize) {
    if !ptr.is_null() {
        let _ = unsafe { Vec::from_raw_parts(ptr, 0, size.max(1)) };
    }
}

/// Check UTF-8 Krell source at `(ptr, len)` and return `(out_ptr << 32) | out_len`.
///
/// # Safety
/// `ptr` must point to `len` valid bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn krell_check(ptr: *const u8, len: usize) -> u64 {
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let src = std::str::from_utf8(slice).unwrap_or("");
    let json = check_source(src).into_bytes().into_boxed_slice();
    let out_len = json.len();
    let out_ptr = json.as_ptr() as u64;
    std::mem::forget(json);
    (out_ptr << 32) | (out_len as u64)
}

/// Run UTF-8 Krell source at `(ptr, len)` via the WASM evaluator and return
/// `(out_ptr << 32) | out_len` pointing to JSON output or error.
///
/// # Safety
/// `ptr` must point to `len` valid bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn krell_run(ptr: *const u8, len: usize) -> u64 {
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let src = std::str::from_utf8(slice).unwrap_or("");
    let json = run_source(src).into_bytes().into_boxed_slice();
    let out_len = json.len();
    let out_ptr = json.as_ptr() as u64;
    std::mem::forget(json);
    (out_ptr << 32) | (out_len as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_check_reports_ok_and_errors() {
        assert_eq!(check_source("fun main() { say(1) }\n"), "{\"ok\":true}");
        let err = check_source("fun main() {\n    let x: int = \"hi\"\n}\n");
        assert!(err.contains("\"ok\":false"), "got: {err}");
        assert!(err.contains("\"line\":2"), "got: {err}");
        assert!(err.contains("\"hint\":"), "got: {err}");
    }

    #[test]
    fn wasm_run_executes_structs_methods_enums_errors_and_hof() {
        let src = r#"
struct Point { x: int, y: int }
impl Point {
    fun sum(self) -> int { return self.x + self.y }
}
enum Light { Red, Green }
impl Light {
    fun label(self) -> string {
        match self {
            Light.Red => return "stop"
            Light.Green => return "go"
        }
    }
}
fun main() {
    let p = Point { x: 3, y: 4 }
    let m = { "a": 10 }
    let xs = map([1, 2, 3], fun(x: int) -> int { return x * 2 })
    let s = reduce(xs, 0, fun(acc: int, x: int) -> int { return acc + x })
    say(p.sum())
    say(Light.Green.label())
    say(m["missing"] or -1)
    say(s)
}
"#;
        let out = run_source(src);
        assert!(out.contains("\"ok\":true"), "got: {out}");
        assert!(out.contains("7\\ngo\\n-1\\n12"), "got: {out}");
    }
}
