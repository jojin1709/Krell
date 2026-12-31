//! Built-in Krell test runner (`krell test [path] [--json] [--seed <u64>]`).
//!
//! Discovers `*_test.krl` files (or runs a single provided file), compiles and
//! executes each with `KRELL_CHECK_LEAKS=1` and `KRELL_TEST_MODE=1`, prints
//! clear pass/fail timing (or machine-readable `--json` output including
//! property failure metadata), and exits with code 1 if any test fails.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use crate::{build_exe, emit_pretty, read_source};

const DEFAULT_TEST_SEED: u64 = 0x5EED_CAFE_1234_5678;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PropFailure {
    name: String,
    seed: String,
    cases: String,
    counterexample: String,
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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
    out
}

/// Extract structured `PROPERTY FAILED [name]: seed=... cases=... counterexample=...`
/// details from test stderr if present.
fn parse_prop_failure(stderr: &str) -> Option<PropFailure> {
    for line in stderr.lines() {
        let Some(rest) = line.strip_prefix("PROPERTY FAILED [") else {
            continue;
        };
        let Some((name, tail)) = rest.split_once("]: ") else {
            continue;
        };
        let mut seed = String::new();
        let mut cases = String::new();
        let mut counterexample = String::new();
        for part in tail.split_whitespace() {
            if let Some(v) = part.strip_prefix("seed=") {
                seed = v.to_string();
            } else if let Some(v) = part.strip_prefix("cases=") {
                cases = v.to_string();
            } else if let Some(v) = part.strip_prefix("counterexample=") {
                counterexample = v.to_string();
            }
        }
        return Some(PropFailure {
            name: name.to_string(),
            seed,
            cases,
            counterexample,
        });
    }
    None
}

/// Recursively collect `*_test.krl` files under `root` in sorted order.
pub fn discover_tests(root: &Path) -> Result<Vec<PathBuf>, String> {
    if !root.exists() {
        return Err(format!("test path `{}` does not exist", root.display()));
    }
    if root.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    let mut out = Vec::new();
    collect_recursive(root, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("could not read `{}`: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("directory entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "target" || name == ".git" || name == "node_modules" {
                continue;
            }
            collect_recursive(&path, out)?;
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.ends_with("_test.krl") {
                out.push(path);
            }
        }
    }
    Ok(())
}

/// Run all discovered `*_test.krl` files and return `ExitCode::SUCCESS` iff all pass.
pub fn cmd_test(
    target: Option<&str>,
    json: bool,
    seed: Option<u64>,
    link_libs: &[String],
    link_paths: &[String],
) -> ExitCode {
    let root = Path::new(target.unwrap_or("."));
    let active_seed = seed.unwrap_or(DEFAULT_TEST_SEED);
    let files = match discover_tests(root) {
        Ok(f) => f,
        Err(e) => {
            if json {
                println!(
                    "{{\"passed\":0,\"failed\":0,\"total\":0,\"seed\":{active_seed},\"error\":\"{}\",\"results\":[]}}",
                    json_escape(&e)
                );
            } else {
                eprintln!("{e}");
            }
            return ExitCode::from(1);
        }
    };
    if files.is_empty() {
        if json {
            println!(
                "{{\"passed\":0,\"failed\":0,\"total\":0,\"seed\":{active_seed},\"results\":[]}}"
            );
        } else {
            println!("No *_test.krl files found under `{}`.", root.display());
        }
        return ExitCode::SUCCESS;
    }

    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut json_items = Vec::new();

    for file in &files {
        let start = Instant::now();
        let file_str = file.to_string_lossy().to_string();
        let source = match read_source(&file_str) {
            Ok(s) => s,
            Err(d) => {
                failed += 1;
                let elapsed = start.elapsed().as_millis();
                if json {
                    json_items.push(format!(
                        "{{\"file\":\"{}\",\"status\":\"fail\",\"duration_ms\":{elapsed},\"error\":\"{}\"}}",
                        json_escape(&file_str),
                        json_escape(&d.message)
                    ));
                } else {
                    println!("FAIL  {} ({elapsed} ms)", file.display());
                    emit_pretty(&d, None);
                }
                continue;
            }
        };
        let (exe, _) = match build_exe(&file_str, &source, None, false, link_libs, link_paths) {
            Ok(res) => res,
            Err(d) => {
                failed += 1;
                let elapsed = start.elapsed().as_millis();
                if json {
                    json_items.push(format!(
                        "{{\"file\":\"{}\",\"status\":\"fail\",\"duration_ms\":{elapsed},\"error\":\"{}\"}}",
                        json_escape(&file_str),
                        json_escape(&d.message)
                    ));
                } else {
                    println!("FAIL  {} ({elapsed} ms)", file.display());
                    emit_pretty(&d, Some(&source));
                }
                continue;
            }
        };
        let out = Command::new(&exe)
            .env("KRELL_CHECK_LEAKS", "1")
            .env("KRELL_TEST_MODE", "1")
            .env("KRELL_TEST_SEED", active_seed.to_string())
            .output();
        let _ = fs::remove_file(&exe);
        let elapsed = start.elapsed().as_millis();

        match out {
            Ok(o) if o.status.success() => {
                passed += 1;
                if json {
                    json_items.push(format!(
                        "{{\"file\":\"{}\",\"status\":\"pass\",\"duration_ms\":{elapsed}}}",
                        json_escape(&file_str)
                    ));
                } else {
                    println!("PASS  {} ({elapsed} ms)", file.display());
                }
            }
            Ok(o) => {
                failed += 1;
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let prop = parse_prop_failure(&stderr);
                if json {
                    let prop_json = match prop {
                        Some(p) => format!(
                            ",\"property\":{{\"name\":\"{}\",\"seed\":\"{}\",\"cases\":\"{}\",\"counterexample\":\"{}\"}}",
                            json_escape(&p.name),
                            json_escape(&p.seed),
                            json_escape(&p.cases),
                            json_escape(&p.counterexample)
                        ),
                        None => String::new(),
                    };
                    json_items.push(format!(
                        "{{\"file\":\"{}\",\"status\":\"fail\",\"duration_ms\":{elapsed},\"error\":\"{}\"{prop_json}}}",
                        json_escape(&file_str),
                        json_escape(&stderr)
                    ));
                } else {
                    println!("FAIL  {} ({elapsed} ms)", file.display());
                    if !stderr.is_empty() {
                        eprintln!("{stderr}");
                    }
                }
            }
            Err(e) => {
                failed += 1;
                let msg = format!("could not execute test binary: {e}");
                if json {
                    json_items.push(format!(
                        "{{\"file\":\"{}\",\"status\":\"fail\",\"duration_ms\":{elapsed},\"error\":\"{}\"}}",
                        json_escape(&file_str),
                        json_escape(&msg)
                    ));
                } else {
                    println!("FAIL  {} ({elapsed} ms)", file.display());
                    eprintln!("{msg}");
                }
            }
        }
    }

    if json {
        println!(
            "{{\"passed\":{passed},\"failed\":{failed},\"total\":{},\"seed\":{active_seed},\"results\":[{}]}}",
            passed + failed,
            json_items.join(",")
        );
    } else {
        println!(
            "\nTest summary: {passed} passed, {failed} failed ({} total)",
            passed + failed
        );
    }
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_only_test_krl_files() {
        let dir = std::env::temp_dir().join(format!("krell_test_disc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("math_test.krl"), "fun main() {}\n").unwrap();
        fs::write(dir.join("helper.krl"), "fun main() {}\n").unwrap();
        fs::write(dir.join("sub").join("str_test.krl"), "fun main() {}\n").unwrap();

        let found = discover_tests(&dir).expect("discover");
        let names: Vec<_> = found
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
            .collect();
        assert_eq!(names, vec!["math_test.krl", "str_test.krl"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_property_failure_line() {
        let stderr = "PROPERTY FAILED [lt_ten]: seed=42 cases=7 counterexample=10\n";
        let p = parse_prop_failure(stderr).expect("parsed");
        assert_eq!(
            p,
            PropFailure {
                name: "lt_ten".to_string(),
                seed: "42".to_string(),
                cases: "7".to_string(),
                counterexample: "10".to_string(),
            }
        );
    }
}
