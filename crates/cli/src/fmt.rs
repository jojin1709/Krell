//! Kestrel source formatter (`kestrel fmt [--check] <file>`).
//!
//! Normalizes indentation (4 spaces per brace depth), trims trailing
//! whitespace, collapses runs of blank lines, and ensures a trailing newline
//! while preserving comments and string literals verbatim.

/// Returns `(delta_before, delta_after)` brace counts on a line, ignoring
/// anything inside `"..."` string literals or `//` line comments.
fn brace_deltas(line: &str) -> (i32, i32) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_str = false;
    let mut leading_close = 0i32;
    let mut saw_code = false;
    let mut balance = 0i32;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if b == b'"' {
            saw_code = true;
            in_str = true;
            i += 1;
            continue;
        }
        if b == b'{' {
            saw_code = true;
            balance += 1;
        } else if b == b'}' {
            if !saw_code {
                leading_close += 1;
            } else {
                balance -= 1;
            }
        } else if !b.is_ascii_whitespace() {
            saw_code = true;
        }
        i += 1;
    }
    (leading_close, balance)
}

/// Format Kestrel source code deterministically (4-space indent, LF newlines,
/// single trailing newline).
pub fn format_source(src: &str) -> String {
    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut depth = 0i32;
    let mut blank_run = 0usize;
    let mut in_block_comment = false;

    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !out.is_empty() && blank_run == 0 {
                out.push('\n');
                blank_run = 1;
            }
            continue;
        }
        blank_run = 0;

        if in_block_comment {
            let indent = "    ".repeat(depth.max(0) as usize);
            out.push_str(&indent);
            out.push_str(trimmed);
            out.push('\n');
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }

        if trimmed.starts_with("/*") && !trimmed.contains("*/") {
            let indent = "    ".repeat(depth.max(0) as usize);
            out.push_str(&indent);
            out.push_str(trimmed);
            out.push('\n');
            in_block_comment = true;
            continue;
        }

        let (leading_close, balance) = brace_deltas(trimmed);
        depth = (depth - leading_close).max(0);
        let indent = "    ".repeat(depth as usize);
        out.push_str(&indent);
        out.push_str(trimmed);
        out.push('\n');
        depth = (depth + balance).max(0);
    }

    // Remove trailing blank line if any, leaving exactly one trailing newline.
    while out.ends_with("\n\n") {
        out.pop();
    }
    if out.is_empty() && !src.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_indentation_and_is_idempotent() {
        let messy = "fun main() {\r\n  let x = 1\r\n\r\n\r\nif (x == 1) {\r\nsay(\"{not a brace}\")   \r\n}\r\n}\r\n";
        let expected =
            "fun main() {\n    let x = 1\n\n    if (x == 1) {\n        say(\"{not a brace}\")\n    }\n}\n";
        let once = format_source(messy);
        assert_eq!(once, expected);
        assert_eq!(format_source(&once), expected);
    }

    #[test]
    fn ignores_braces_in_line_comments() {
        let src = "fun main() {\n// {\nlet x = 1\n}\n";
        let expected = "fun main() {\n    // {\n    let x = 1\n}\n";
        assert_eq!(format_source(src), expected);
    }
}
