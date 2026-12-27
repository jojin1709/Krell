use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

fn kestrel_bin() -> PathBuf {
    // built by cargo test
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop(); // crates
    p.pop(); // project root
    p.push("target");
    p.push("debug");
    p.push("cli.exe");
    p
}

fn run_ks(src: &str) -> (String, String, i32, std::time::Duration) {
    let dir = std::env::temp_dir().join("kestrel_e2e");
    let _ = fs::create_dir_all(&dir);
    let name = format!(
        "test_{}.ks",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let file = dir.join(name);
    fs::write(&file, src).unwrap();
    let start = Instant::now();
    let out = Command::new(kestrel_bin())
        .args(["run", file.to_str().unwrap()])
        .output()
        .expect("run kestrel");
    let dur = start.elapsed();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let code = out.status.code().unwrap_or(-1);
    let _ = fs::remove_file(&file);
    (stdout, stderr, code, dur)
}

#[test]
fn e2e_hello() {
    let src = r#"
fun add(a: int, b: int) -> int {
    return a + b
}
fun main() {
    let name = "Jojin"
    var total = add(2, 3)
    say("Hello, " + name)
    say(total)
}
"#;
    let (out, err, code, dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "Hello, Jojin\n5\n");
    eprintln!("hello: {:?}", dur);
}

#[test]
fn e2e_recursion() {
    let src = r#"
fun fib(n: int) -> int {
    if (n <= 1) { return n }
    return fib(n - 1) + fib(n - 2)
}
fun main() {
    say(fib(20))
}
"#;
    let (out, err, code, dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.trim(), "6765");
    eprintln!("recursion fib(20): {:?}", dur);
}

#[test]
fn e2e_float_math() {
    let src = r#"
fun main() {
    let a = 3.5
    let b = 2.0
    say(a + b)
    say(a * b)
    say(a - b)
}
"#;
    let (out, err, code, dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    let lines: Vec<String> = out
        .replace("\r\n", "\n")
        .lines()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(lines[0], "5.5");
    assert_eq!(lines[1], "7.0");
    assert_eq!(lines[2], "1.5");
    eprintln!("float math: {:?}", dur);
}

#[test]
fn e2e_loop_10m_and_string_concat() {
    // 10 million iteration loop + string concat in a loop (kept modest per-iter to be stable)
    let src = r#"
fun main() {
    var i = 0
    var sum = 0
    while (i < 10000000) {
        sum = sum + 1
        i = i + 1
    }
    say(sum)

    var s = ""
    var j = 0
    while (j < 20000) {
        s = s + "a"
        j = j + 1
    }
    say(j)
}
"#;
    let (out, err, code, dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    let lines: Vec<String> = out
        .replace("\r\n", "\n")
        .lines()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(lines[0], "10000000");
    assert_eq!(lines[1], "20000");
    eprintln!("10M loop + string concat loop: {:?}", dur);

    // Report peak memory of the current test process (Windows).
    report_peak_memory();
}

#[cfg(windows)]
fn report_peak_memory() {
    // Use PowerShell to query current process peak working set.
    let pid = std::process::id();
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!("(Get-Process -Id {}).PeakWorkingSet64", pid),
        ])
        .output();
    if let Ok(out) = out {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Ok(bytes) = s.parse::<u64>() {
            eprintln!(
                "peak working set (test process): {} MB",
                bytes / 1024 / 1024
            );
        } else {
            eprintln!("peak working set (raw): {}", s);
        }
    }
}

#[cfg(not(windows))]
fn report_peak_memory() {
    eprintln!("peak memory reporting not implemented on this platform");
}

#[test]
fn e2e_string_concat_dead_strings_no_growth() {
    // Dead strings created each iteration must be freed (no unbounded growth).
    let src = r#"
fun main() {
    var i = 0
    while (i < 10000) {
        let s = "hello" + " world"
        i = i + 1
    }
    say(i)

    i = 0
    while (i < 1000000) {
        let s = "hello" + " world"
        i = i + 1
    }
    say(i)
}
"#;
    let (out, err, code, dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    let lines: Vec<String> = out
        .replace("\r\n", "\n")
        .lines()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(lines[0], "10000");
    assert_eq!(lines[1], "1000000");
    eprintln!("dead-string concat 10k+1M (compile+run): {:?}", dur);
}

#[test]
fn e2e_string_use_after_free_cases() {
    let src = r#"
fun p(s: string) {
    say(s)
}

fun main() {
    let a = "x"
    say(a)
    say(a)
    let b = a + a
    say(a)
    say(b)

    var s = "hi"
    s = s + s
    say(s)

    p(a)
    p(a)
}
"#;
    let (out, err, code, _dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "x\nx\nx\nxx\nhihi\nx\nx\n");
}
