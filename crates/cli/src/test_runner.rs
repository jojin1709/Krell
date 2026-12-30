//! Built-in Krell test runner (`krell test [path]`).
//!
//! Discovers `*_test.krl` files (or runs a single provided file), compiles and
//! executes each with `KRELL_CHECK_LEAKS=1`, prints clear pass/fail timing,
//! and exits with code 1 if any test fails.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use crate::{build_exe, emit_pretty, read_source};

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
pub fn cmd_test(target: Option<&str>) -> ExitCode {
    let root = Path::new(target.unwrap_or("."));
    let files = match discover_tests(root) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    if files.is_empty() {
        println!("No *_test.krl files found under `{}`.", root.display());
        return ExitCode::SUCCESS;
    }

    let mut passed = 0usize;
    let mut failed = 0usize;

    for file in &files {
        let start = Instant::now();
        let file_str = file.to_string_lossy().to_string();
        let source = match read_source(&file_str) {
            Ok(s) => s,
            Err(d) => {
                failed += 1;
                println!(
                    "FAIL  {} ({} ms)",
                    file.display(),
                    start.elapsed().as_millis()
                );
                emit_pretty(&d, None);
                continue;
            }
        };
        let (exe, _) = match build_exe(&file_str, &source, None) {
            Ok(res) => res,
            Err(d) => {
                failed += 1;
                println!(
                    "FAIL  {} ({} ms)",
                    file.display(),
                    start.elapsed().as_millis()
                );
                emit_pretty(&d, Some(&source));
                continue;
            }
        };
        let out = Command::new(&exe)
            .env("KRELL_CHECK_LEAKS", "1")
            .env("KRELL_TEST_MODE", "1")
            .output();
        let _ = fs::remove_file(&exe);
        let elapsed = start.elapsed().as_millis();

        match out {
            Ok(o) if o.status.success() => {
                passed += 1;
                println!("PASS  {} ({elapsed} ms)", file.display());
            }
            Ok(o) => {
                failed += 1;
                println!("FAIL  {} ({elapsed} ms)", file.display());
                let stderr = String::from_utf8_lossy(&o.stderr);
                if !stderr.trim().is_empty() {
                    eprintln!("{stderr}");
                }
            }
            Err(e) => {
                failed += 1;
                println!("FAIL  {} ({elapsed} ms)", file.display());
                eprintln!("could not execute test binary: {e}");
            }
        }
    }

    println!(
        "\nTest summary: {passed} passed, {failed} failed ({} total)",
        passed + failed
    );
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
}
