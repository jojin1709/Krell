use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

fn krell_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_krell"))
}

fn run_ks(src: &str) -> (String, String, i32, std::time::Duration) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join("krell_e2e");
    let _ = fs::create_dir_all(&dir);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        "test_{}_{}_{}.krl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        seq
    );
    let file = dir.join(name);
    fs::write(&file, src).unwrap();
    let start = Instant::now();
    let out = Command::new(krell_bin())
        .env("KRELL_CHECK_LEAKS", "1")
        .args(["run", file.to_str().unwrap()])
        .output()
        .expect("run krell");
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

#[test]
fn e2e_m2_structs_nested_arrays_push_len_aliasing() {
    let src = r#"
struct Point {
    x: int,
    y: float,
    label: string,
}

fun bump(p: Point, xs: [int]) {
    p.x = p.x + 1
    push(xs, 99)
}

fun main() {
    let p = Point { label: "a", y: 2.5, x: 10 }
    let alias_p = p
    alias_p.x = 20
    say(p.x)
    say(p.y)
    say(p)

    let xs = [1, 2, 3]
    var ys = xs
    ys[0] = 42
    say(xs[0])
    push(xs, 4)
    say(len(xs))
    say(xs)

    bump(p, xs)
    say(p.x)
    say(len(xs))

    // Self-assign safety
    ys = ys
    xs[0] = xs[0]
    say(xs[0])

    // Nested arrays & array of structs
    let grid: [[int]] = [[1, 2], []]
    push(grid[1], 3)
    say(grid[1][0])

    let pts = [p]
    push(pts, Point { x: 5, y: 1.0, label: "b" })
    say(len(pts))
    say(pts[1].label)
}
"#;
    let (out, err, code, _dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    let lines: Vec<String> = out
        .replace("\r\n", "\n")
        .lines()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        lines,
        vec![
            "20",
            "2.5",
            "Point { x: 20, y: 2.5, label: \"a\" }",
            "42",
            "4",
            "[42, 2, 3, 4]",
            "21",
            "5",
            "42",
            "3",
            "2",
            "b",
        ]
    );
}

#[test]
fn e2e_m2_for_in_and_early_return_inside_loop() {
    let src = r#"
fun find_first(xs: [string], target: string) -> string {
    for s in xs {
        if (s == target) {
            return s
        }
    }
    return "none"
}

fun main() {
    let xs = [10, 20, 30]
    var sum = 0
    for v in xs {
        sum = sum + v
        // Push during iteration must not cause an infinite loop (snapshot length).
        push(xs, v + 1)
    }
    say(sum)
    say(len(xs))

    let words = ["alpha", "beta", "gamma"]
    say(find_first(words, "beta"))
    say(find_first(words, "delta"))
}
"#;
    let (out, err, code, _dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "60\n6\nbeta\nnone\n");
}

#[test]
fn e2e_m2_oob_and_div_zero_errors() {
    // 1. Out-of-bounds read
    let oob_read = "fun main() {\n    let xs = [1, 2, 3]\n    say(xs[5])\n}\n";
    let (_out, err, code, _) = run_ks(oob_read);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains("runtime error at"), "stderr: {err}");
    assert!(err.contains(":3"), "expected line 3, stderr: {err}");
    assert!(err.contains("out of bounds"), "stderr: {err}");

    // 2. Negative index read
    let oob_neg = "fun main() {\n    let xs = [1, 2]\n    say(xs[-1])\n}\n";
    let (_out, err, code, _) = run_ks(oob_neg);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains(":3"), "expected line 3, stderr: {err}");
    assert!(err.contains("out of bounds"), "stderr: {err}");

    // 3. Out-of-bounds write
    let oob_write = "fun main() {\n    let xs = [1, 2]\n    xs[9] = 4\n}\n";
    let (_out, err, code, _) = run_ks(oob_write);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains(":3"), "expected line 3, stderr: {err}");
    assert!(err.contains("out of bounds"), "stderr: {err}");

    // 4. Int divide by zero
    let dz_int = "fun main() {\n    let z = 0\n    say(10 / z)\n}\n";
    let (_out, err, code, _) = run_ks(dz_int);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains(":3"), "expected line 3, stderr: {err}");
    assert!(err.contains("division by zero"), "stderr: {err}");

    // 5. Int modulo by zero
    let mod_int = "fun main() {\n    let z = 0\n    say(10 % z)\n}\n";
    let (_out, err, code, _) = run_ks(mod_int);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains(":3"), "expected line 3, stderr: {err}");
    assert!(err.contains("division by zero"), "stderr: {err}");

    // 6. Float divide by zero
    let dz_flt = "fun main() {\n    let z = 0.0\n    say(1.0 / z)\n}\n";
    let (_out, err, code, _) = run_ks(dz_flt);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains(":3"), "expected line 3, stderr: {err}");
    assert!(err.contains("division by zero"), "stderr: {err}");

    // 7. i64::MIN / -1 overflow trap guard
    let min_ovf =
        "fun main() {\n    let m = -9223372036854775807 - 1\n    let n = -1\n    say(m / n)\n}\n";
    let (_out, err, code, _) = run_ks(min_ovf);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains(":4"), "expected line 4, stderr: {err}");
    assert!(err.contains("overflow"), "stderr: {err}");
}

#[test]
fn e2e_examples_structs_and_arrays() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();

    let structs_src = fs::read_to_string(root.join("examples/structs.krl")).expect("read structs");
    let (out, err, code, _) = run_ks(&structs_src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "origin\n3\n4\nPoint { x: 3, y: 4, label: \"origin\" }\n"
    );

    let arrays_src = fs::read_to_string(root.join("examples/arrays.krl")).expect("read arrays");
    let (out, err, code, _) = run_ks(&arrays_src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "4\n[10, 25, 30, 40]\n105\nAda\nGrace\n"
    );
}

#[test]
fn e2e_review_return_empty_string_array() {
    let src = r#"
fun empty_strs() -> [string] {
    return []
}
fun main() {
    let xs = empty_strs()
    push(xs, "hello")
    push(xs, "world")
    say(xs)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "[\"hello\", \"world\"]\n");
}

#[test]
fn e2e_task4_known_strings_shadowing_in_else() {
    let src = r#"
fun main() {
    let a = "outer"
    if (false) {
        let a = "inner"
        say(a)
    } else {
        say(a + "!")
    }
    say(a)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "outer!\nouter\n");
}

#[test]
fn e2e_task4_else_if_break_continue_nested_with_heap() {
    let src = r#"
fun main() {
    // 1. else if chain
    let n = 2
    if (n == 1) {
        say("one")
    } else if (n == 2) {
        say("two")
    } else {
        say("other")
    }

    // 2. while with continue/break and heap values in nested if scopes
    var i = 0
    var sum = 0
    while (i < 6) {
        let tmp_arr = [i, i + 1]
        let tmp_str = "iter" + "!"
        i = i + 1
        if (i == 2) {
            let skip = "skip" + "!"
            continue
        } else if (i == 5) {
            let done = ["stop"]
            break
        }
        sum = sum + tmp_arr[0]
    }
    say(sum)

    // 3. for-in with continue/break and string/array elements
    let words = ["a", "b", "c", "d"]
    var kept = 0
    for w in words {
        let local_arr = [w]
        if (w == "b") {
            let inner = "drop" + "!"
            continue
        }
        if (w == "d") {
            break
        }
        kept = kept + len(local_arr)
    }
    say(kept)

    // 4. Nested loops: for-in inside while with inner break/continue
    var outer = 0
    var inner_count = 0
    while (outer < 3) {
        let outer_buf = [outer]
        outer = outer + 1
        let items = ["x", "y", "z"]
        for it in items {
            if (it == "y") {
                continue
            }
            if (it == "z") {
                break
            }
            inner_count = inner_count + len(outer_buf)
        }
    }
    say(inner_count)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "two\n5\n2\n3\n");
}

#[test]
fn e2e_m3_errors_or_short_circuit_try_catch_and_leaks() {
    let src = r#"
fun divide(a: int, b: int) -> int ! {
    if (b == 0) {
        fail "cannot divide by zero"
    }
    return a / b
}

fun side_effect() -> int {
    say("FALLBACK RAN")
    return 99
}

fun load_name(ok: bool) -> string ! {
    let tmp = ["a", "b"]
    if (!ok) {
        fail "load failed"
    }
    return tmp[0] + tmp[1]
}

fun chain_fail(ok: bool) -> string ! {
    let held = ["keep", "me"]
    let name = try load_name(ok)
    return name + "!"
}

fun must_be_positive(n: int) -> ! {
    if (n <= 0) {
        fail "must be positive"
    }
}

fun main() {
    // `or` MUST NOT run fallback on success
    let a = divide(10, 2) or side_effect()
    say(a)

    // `or` runs fallback on error
    let b = divide(10, 0) or 42
    say(b)

    // `try` propagation + heap values released on both ok and err paths
    let s1 = chain_fail(true) or "fallback1"
    say(s1)
    let s2 = chain_fail(false) or "fallback2"
    say(s2)

    // `catch` receives error string and exits cleanly
    let msg = load_name(false) catch err {
        say("caught: " + err)
        return
    }
    say(msg)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "5\n42\nab!\nfallback2\ncaught: load failed\n"
    );

    // Void-or-error `-> !` handled with catch
    let void_src = r#"
fun check_pos(n: int) -> ! {
    if (n <= 0) {
        fail "negative"
    }
}
fun main() {
    check_pos(5) catch err {
        say(err)
        return
    }
    say("ok")
    check_pos(0) catch err {
        say("err: " + err)
        return
    }
    say("unreachable")
}
"#;
    let (out, err, code, _) = run_ks(void_src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "ok\nerr: negative\n");
}

#[test]
fn e2e_m3_main_fallible_exits_1_with_message() {
    let src = r#"
fun boom() -> int ! {
    let held = ["x", "y"]
    fail "something broke"
}
fun main() -> ! {
    let v = try boom()
    say(v)
}
"#;
    let (_out, err, code, _) = run_ks(src);
    assert_eq!(code, 1, "expected exit 1, stderr: {err}");
    assert!(err.contains("something broke"), "stderr: {err}");
}

#[test]
fn e2e_m3_maps_and_example() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();

    let maps_src = fs::read_to_string(root.join("examples/maps.krl")).expect("read maps.krl");
    let (out, err, code, _) = run_ks(&maps_src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "3\ntrue\n{\"alice\": 15, \"bob\": 20, \"carol\": 30}\n20\n-1\nalice\nbob\ncarol\n[\"alice\", \"bob\", \"carol\"]\ntrue\n2\n"
    );

    // Nested map + missing key via try/catch + mutating during for-in (snapshot)
    let nested = r#"
fun fetch(m: map[string, [string]], k: string) -> [string] ! {
    return try m[k]
}
fun main() {
    let groups: map[string, [string]] = {}
    groups["a"] = ["x", "y"]
    groups["b"] = ["z"]
    for k in groups {
        groups["extra"] = ["e"]
    }
    say(len(groups))
    let got = fetch(groups, "a") or []
    say(got)
    let miss = fetch(groups, "nope") catch err {
        say("miss: " + err)
        return
    }
    say(miss)
}
"#;
    let (out, err, code, _) = run_ks(nested);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "3\n[\"x\", \"y\"]\nmiss: key not found\n"
    );
}

#[test]
fn e2e_m3_modules_diamond_missing_and_circular() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static MOD_SEQ: AtomicU64 = AtomicU64::new(0);

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();

    // 1. Run examples/modules/main.krl
    let mod_main = root.join("examples/modules/main.krl");
    let out = Command::new(krell_bin())
        .env("KRELL_CHECK_LEAKS", "1")
        .args(["run", mod_main.to_str().unwrap()])
        .output()
        .expect("run modules example");
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "20\nready!\n");

    // 2. Diamond import: main -> b, main -> c, b -> base, c -> base
    let tmp = std::env::temp_dir().join("krell_e2e_mods").join(format!(
        "case_{}_{}",
        std::process::id(),
        MOD_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&tmp).unwrap();
    fs::write(tmp.join("base.krl"), "fun base_val() -> int { return 7 }\n").unwrap();
    fs::write(
        tmp.join("b.krl"),
        "import \"base.krl\"\nfun get_b() -> int { return base.base_val() + 1 }\n",
    )
    .unwrap();
    fs::write(
        tmp.join("c.krl"),
        "import \"base.krl\"\nfun get_c() -> int { return base.base_val() * 2 }\n",
    )
    .unwrap();
    let d_main = tmp.join("main.krl");
    fs::write(
        &d_main,
        "import \"b.krl\"\nimport \"c.krl\"\nfun main() { say(b.get_b() + c.get_c()) }\n",
    )
    .unwrap();
    let out = Command::new(krell_bin())
        .env("KRELL_CHECK_LEAKS", "1")
        .args(["run", d_main.to_str().unwrap()])
        .output()
        .expect("run diamond");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "22");

    // 3. Missing file error
    let miss_main = tmp.join("miss.krl");
    fs::write(&miss_main, "import \"nope.krl\"\nfun main() {}\n").unwrap();
    let out = Command::new(krell_bin())
        .args(["check", miss_main.to_str().unwrap()])
        .output()
        .expect("check missing");
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("could not find imported file"),
        "stderr: {err}"
    );

    // 4. Circular import error: x.krl -> y.krl -> x.krl
    let cx = tmp.join("x.krl");
    let cy = tmp.join("y.krl");
    fs::write(&cx, "import \"y.krl\"\nfun main() {}\n").unwrap();
    fs::write(&cy, "import \"x.krl\"\nfun f() -> int { return 1 }\n").unwrap();
    let out = Command::new(krell_bin())
        .args(["check", cx.to_str().unwrap()])
        .output()
        .expect("check circular");
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("circular import"), "stderr: {err}");
    assert!(err.contains("x.krl -> y.krl -> x.krl"), "stderr: {err}");

    // 5. Duplicate alias error
    let dup = tmp.join("dup.krl");
    fs::write(
        &dup,
        "import \"b.krl\" as m\nimport \"c.krl\" as m\nfun main() {}\n",
    )
    .unwrap();
    let out = Command::new(krell_bin())
        .args(["check", dup.to_str().unwrap()])
        .output()
        .expect("check dup");
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("duplicate import alias"), "stderr: {err}");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn e2e_bug_trailing_catch_and_if_return_jump_target() {
    let src = r#"
fun may_fail(flag: bool) -> ! {
    if flag {
        fail "boom"
    }
}

fun call_catch_last(flag: bool) {
    let msg = "local" + "!"
    may_fail(flag) catch err {
        say(err + " " + msg)
        return
    }
}

fun call_if_last(flag: bool) {
    let msg = "ok" + "!"
    if flag {
        say(msg)
        return
    }
}

fun main() {
    call_catch_last(true)
    call_catch_last(false)
    call_if_last(true)
    call_if_last(false)
    say("done")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "boom local!\nok!\ndone\n");
}

#[test]
fn e2e_examples_todo_multifile() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let todo_main = root.join("examples/todo/main.krl");
    let out = Command::new(krell_bin())
        .env("KRELL_CHECK_LEAKS", "1")
        .args(["run", todo_main.to_str().unwrap()])
        .output()
        .expect("run todo example");
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
Caught add error: task title cannot be empty
Caught add error: priority must be between 1 and 3
Completed task id: 1
Caught complete error: key not found
Next urgent: Benchmark maps
Removed: Write docs
Board:
  [done] Fix parser edge case
  [low] Clean up examples
  [urgent] Benchmark maps
Pending: 2
Lookup id3: Clean up examples
Lookup id2: <missing>
p1: 1
p2: 0
p3: 1
Last id: 4
"
    );
}

#[test]
fn e2e_usability_and_or_str_pop_remove_at_and_void_catch() {
    let src = r#"
fun boom() -> bool {
    say("SHOULD NOT RUN")
    return true
}

fun may_fail_void(flag: bool) -> ! {
    if flag {
        fail "oops"
    }
}

fun main() {
    // Short-circuit && and ||
    if false && boom() {
        say("bad1")
    }
    if true || boom() {
        say("short-ok")
    }

    // str() for int, float, bool
    say("i=" + str(42) + " f=" + str(3.5) + " b=" + str(true) + "/" + str(false))

    // pop() and remove_at()
    let xs = ["a", "b", "c", "d"]
    let last = pop(xs)
    let mid = remove_at(xs, 1)
    say(last + "," + mid + ",len=" + str(len(xs)))
    say(xs)

    // Non-diverging catch on void fallible call
    may_fail_void(true) catch err {
        say("caught: " + err)
    }
    say("continued")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "\
short-ok
i=42 f=3.5 b=true/false
d,b,len=2
[\"a\", \"c\"]
caught: oops
continued
"
    );

    // pop() on empty array gives friendly error with file:line and exit 1
    let (_, err, code, _) = run_ks("fun main() {\n    let xs: [int] = []\n    say(pop(xs))\n}\n");
    assert_eq!(code, 1);
    assert!(err.contains("empty array"), "stderr: {err}");
    assert!(err.contains(":3"), "stderr: {err}");

    // remove_at() out of bounds gives friendly error with file:line and exit 1
    let (_, err, code, _) =
        run_ks("fun main() {\n    let xs = [1]\n    say(remove_at(xs, 5))\n}\n");
    assert_eq!(code, 1);
    assert!(err.contains("out of bounds"), "stderr: {err}");
    assert!(err.contains(":3"), "stderr: {err}");

    // Void catch binding caret points at call expression (not `err`)
    let tmp = std::env::temp_dir().join(format!("krell_caret_{}.krl", std::process::id()));
    fs::write(
        &tmp,
        "fun v() -> ! { fail \"x\" }\nfun main() {\n    let a = v() catch err {\n        return\n    }\n}\n",
    )
    .unwrap();
    let out = Command::new(krell_bin())
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .expect("check caret");
    assert_eq!(out.status.code(), Some(1));
    let json = String::from_utf8_lossy(&out.stdout);
    assert!(
        json.contains("\"col\":14"),
        "expected caret near `v()` (col 14, not `err` at col 23), got: {json}"
    );

    // build -o <path>
    let custom_exe = std::env::temp_dir()
        .join(format!("krell_custom_out_{}", std::process::id()))
        .join("my_app.exe");
    fs::write(&tmp, "fun main() { say(\"built-custom\") }\n").unwrap();
    let out = Command::new(krell_bin())
        .args([
            "build",
            tmp.to_str().unwrap(),
            "-o",
            custom_exe.to_str().unwrap(),
        ])
        .output()
        .expect("build -o");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(custom_exe.exists(), "custom exe missing: {:?}", custom_exe);
    let run_out = Command::new(&custom_exe).output().expect("run custom exe");
    assert_eq!(run_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "built-custom"
    );
    let _ = fs::remove_file(&tmp);
    let _ = fs::remove_dir_all(custom_exe.parent().unwrap());
}

#[test]
fn e2e_branching_exprs_preserve_operand_stack_everywhere() {
    let src = r#"
struct Pair {
    first: string,
    second: string,
}

fun join_pair(a: string, b: string) -> string {
    return a + ":" + b
}

fun pick_ok(m: map[string, string], k: string) -> string ! {
    let v = try m[k]
    return v
}

fun main() -> ! {
    let m: map[string, string] = { "k1": "hit1", "k2": "hit2" }
    let nums: map[string, int] = { "i": 1 }

    // 1. Function arguments (including string concat before `or`, `try`, `&&`/`||`)
    say(join_pair("a" + "b", m["x"] or "none"))
    say(join_pair("c" + "d", try pick_ok(m, "k1")))
    let flag_fn = (m["x"] or "no") == "no"
    say(str(flag_fn) + ":" + str(true && (false || true)))

    // 2. Array literal
    let arr = ["a" + "b", m["x"] or "none", try pick_ok(m, "k2")]
    say(arr)

    // 3. Map literal (both value and key positions)
    let mp = {
        "a": m["x"] or "none",
        (m["k1"] or "fallback"): "v" + "2",
    }
    say(mp)

    // 4. Struct literal
    let pr = Pair {
        first: "a" + "b",
        second: m["x"] or "none",
    }
    say(pr)

    // 5. push()
    let xs: [string] = []
    push(xs, m["x"] or "pushed")
    push(xs, try pick_ok(m, "k1"))
    say(xs)

    // 6. Index read & write
    say(xs[nums["missing"] or 0])
    xs[nums["i"] or 0] = m["x"] or "replaced"
    say(xs)

    // 7. Field assignment
    pr.second = m["k2"] or "none"
    say(pr)

    // 8. Binary operator with branching RHS
    say("p" + str(1) + ": " + str(nums["i"] or 0))
    say("q" + str(2) + ": " + str(nums["missing"] or 9))
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "\
ab:none
cd:hit1
true:true
[\"ab\", \"none\", \"hit2\"]
{\"a\": \"none\", \"hit1\": \"v2\"}
Pair { first: \"ab\", second: \"none\" }
[\"pushed\", \"hit1\"]
pushed
[\"pushed\", \"replaced\"]
Pair { first: \"ab\", second: \"hit2\" }
p1: 1
q2: 9
"
    );
}

#[test]
fn e2e_m4_1_strings_and_malayalam() {
    let src = r#"
fun main() -> ! {
    let ml = "നമസ്കാരം"
    say(len(ml))
    say(substr(ml, 0, 2))
    say(len(trim("  മലയാളം  ")))
    say(to_upper("hello"))
    say(to_lower("WORLD"))
    say(contains(ml, "മസ്"))
    say(starts_with(ml, "നമ"))
    say(ends_with(ml, "രം"))
    say(replace("a-b-c", "-", "·"))

    let parts = try split("ഒന്ന്,രണ്ട്,മൂന്ന്", ",")
    say(len(parts))
    say(parts[1])

    let _bad = split("abc", "") catch err {
        say("split-err: " + err)
        return
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "\
8
നമ
6
HELLO
world
true
true
true
a·b·c
3
രണ്ട്
split-err: split separator cannot be empty
"
    );

    let parse_src = r#"
fun main() -> ! {
    let n = try parse_int("  42 ")
    let f = try parse_float("3.5")
    say(str(n) + ":" + str(f))
    say(parse_int("nope") or -1)
    let _pf = parse_float("bad") catch err {
        say(contains(err, "float"))
        return
    }
}
"#;
    let (out, err, code, _) = run_ks(parse_src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "42:3.5\n-1\ntrue\n");

    // substr out of range gives friendly error with file:line and exit 1
    let (_, err, code, _) = run_ks("fun main() {\n    say(substr(\"നമസ്കാരം\", 5, 10))\n}\n");
    assert_eq!(code, 1);
    assert!(err.contains("substr(5, 10) out of range"), "stderr: {err}");
    assert!(err.contains(":2"), "stderr: {err}");
}

#[test]
fn e2e_m4_2_math_and_conversions() {
    let src = r#"
fun main() -> ! {
    say(abs(-7))
    say(abs(-2.5))
    say(min(3, 9))
    say(max(3, 9))
    say(min(1.5, 0.5))
    say(max(1.5, 0.5))
    say(floor(3.9))
    say(ceil(3.1))
    say(round(3.6))
    say(sqrt(9.0))
    say(pow(2.0, 5.0))
    say(to_float(7))
    say(try to_int(42.9))
    let bad = sqrt(-1.0)
    say(str(bad))
    say(to_int(bad) or -99)
    say(to_int(pow(10.0, 30.0)) or -88)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "\
7
2.5
3
9
0.5
1.5
3.0
4.0
4.0
3.0
32.0
7.0
42
NaN
-99
-88
"
    );
}

#[test]
fn e2e_m4_3_file_io_input_and_malayalam() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp_dir = std::env::temp_dir().join(format!("krell_m4_3_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();
    let data_path = tmp_dir.join("notes.txt");
    let data_escaped = data_path.to_str().unwrap().replace('\\', "\\\\");
    let missing_escaped = tmp_dir
        .join("nope.txt")
        .to_str()
        .unwrap()
        .replace('\\', "\\\\");
    let src_path = tmp_dir.join("io_test.krl");
    let exe_path = tmp_dir.join("io_test.exe");

    let src = format!(
        r#"
fun main() -> ! {{
    let p = "{data_escaped}"
    say(file_exists(p))
    try write_file(p, "നമസ്കാരം\n")
    try append_file(p, "മലയാളം")
    say(file_exists(p))
    let saved = try read_file(p)
    say(saved)
    say(len(saved))
    say(read_file("{missing_escaped}") or "missing-ok")

    let line = try input("Name: ")
    say("Hi " + line)
    say(input("EOF: ") or "eof-ok")
}}
"#
    );
    fs::write(&src_path, src).unwrap();

    let build = Command::new(krell_bin())
        .args([
            "build",
            src_path.to_str().unwrap(),
            "-o",
            exe_path.to_str().unwrap(),
        ])
        .output()
        .expect("build io_test");
    assert_eq!(
        build.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    let mut child = Command::new(&exe_path)
        .env("KRELL_CHECK_LEAKS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn io_test");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all("ജോജിൻ\n".as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait io_test");
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
false
true
നമസ്കാരം
മലയാളം
15
missing-ok
Name: Hi ജോജിൻ
EOF: eof-ok
"
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn e2e_m4_4_json_serde_malayalam_and_depth() {
    let src = r#"
fun main() -> ! {
    // Build JSON object with Malayalam text, int, float, bool, array
    let obj = json_object()
    try json_set(obj, "greeting", json_from_str("നമസ്കാരം"))
    try json_set(obj, "port", json_from_int(8080))
    try json_set(obj, "ratio", json_from_float(1.5))
    try json_set(obj, "ok", json_from_bool(true))

    let items = json_array()
    try json_push(items, json_from_str("ഒന്ന്"))
    try json_push(items, json_from_str("രണ്ട്"))
    try json_set(obj, "items", items)

    // Deep-copy semantics: self-nesting copies instead of creating a cycle (zero leaks!)
    let self_test = json_object()
    try json_set(self_test, "k", json_from_str("v"))
    try json_set(self_test, "copy", self_test)
    say(json_stringify(self_test))

    // Round-trip stringify -> parse -> typed getters
    let raw = json_stringify(obj)
    let parsed = try json_parse(raw)
    say(try json_as_string(try json_get(parsed, "greeting")))
    say(try json_as_int(try json_get(parsed, "port")))
    say(try json_as_float(try json_get(parsed, "ratio")))
    say(try json_as_bool(try json_get(parsed, "ok")))
    say(try json_as_string(try json_at(try json_get(parsed, "items"), 1)))

    // Invalid JSON error
    let _bad = json_parse("{bad") or json_object()
    say("bad-handled")

    // Nesting depth limit (> 128) rejected cleanly
    var deep = ""
    var i = 0
    while i < 140 {
        deep = deep + "["
        i = i + 1
    }
    i = 0
    while i < 140 {
        deep = deep + "]"
        i = i + 1
    }
    let _d = json_parse(deep) catch err {
        say(contains(err, "depth") || contains(err, "recursion"))
        return
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "\
{\"copy\":{\"k\":\"v\"},\"k\":\"v\"}
നമസ്കാരം
8080
1.5
true
രണ്ട്
bad-handled
true
"
    );
}

#[test]
fn e2e_deep_recursion_friendly_error() {
    // 1. Small stack frame: 100,000 nested calls succeed (minus 1 for main -> 99,999).
    let small_ok = r#"
fun down(n: int) -> int {
    if n == 0 {
        return 0
    }
    return down(n - 1) + 1
}
fun main() {
    say(down(99998))
}
"#;
    let (out, err, code, _) = run_ks(small_ok);
    assert_eq!(code, 0, "small frame 100k stderr: {err}");
    assert_eq!(out.trim(), "99998");

    // 2. Large stack frame (16 live locals across the recursive call): 99,998 nested calls succeed.
    let large_ok = r#"
fun down_big(n: int) -> int {
    let a1 = n + 1
    let a2 = n + 2
    let a3 = n + 3
    let a4 = n + 4
    let a5 = n + 5
    let a6 = n + 6
    let a7 = n + 7
    let a8 = n + 8
    let a9 = n + 9
    let a10 = n + 10
    let a11 = n + 11
    let a12 = n + 12
    let a13 = n + 13
    let a14 = n + 14
    let a15 = n + 15
    let a16 = n + 16
    if n == 0 {
        return 0
    }
    let r = down_big(n - 1)
    if a1 + a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + a10 + a11 + a12 + a13 + a14 + a15 + a16 >= 0 {
        return r + 1
    }
    return r
}
fun main() {
    say(down_big(99998))
}
"#;
    let (out, err, code, _) = run_ks(large_ok);
    assert_eq!(code, 0, "large frame 100k stderr: {err}");
    assert_eq!(out.trim(), "99998");

    // 3. Too deep (> 100,000 calls): friendly runtime error, exit code 1, never a crash.
    let too_deep =
        "fun boom(n: int) -> int {\n    return boom(n + 1) + 1\n}\nfun main() {\n    say(boom(0))\n}\n";
    let (_, err, code, _) = run_ks(too_deep);
    assert_eq!(code, 1, "expected exit code 1, stderr: {err}");
    assert!(
        err.contains("maximum call depth"),
        "expected friendly call-depth error, got: {err}"
    );
}

#[test]
fn e2e_m5_resource_contracts_steps_memory_and_nesting() {
    // 1. Within step & memory budget: succeeds with zero leaks.
    let ok_src = r#"
@limit(memory: 64KB, steps: 1_000)
fun sum_up(n: int) -> int {
    var total = 0
    var i = 0
    while (i < n) {
        total = total + i
        i = i + 1
    }
    return total
}
fun main() {
    say(sum_up(10))
}
"#;
    let (out, err, code, _) = run_ks(ok_src);
    assert_eq!(code, 0, "ok_src stderr: {err}");
    assert_eq!(out.trim(), "45");

    // 2. Step limit exceeded in a loop: friendly error, exit code 1.
    let step_fail = r#"
@limit(steps: 25)
fun spin() {
    var i = 0
    while (true) {
        i = i + 1
    }
}
fun main() {
    spin()
}
"#;
    let (_, err, code, _) = run_ks(step_fail);
    assert_eq!(code, 1, "expected exit code 1, stderr: {err}");
    assert!(
        err.contains("step limit exceeded") && err.contains("spin"),
        "unexpected step error: {err}"
    );

    // 3. Memory limit exceeded by growing an array: friendly error, exit code 1.
    let mem_fail = r#"
@limit(memory: 1KB)
fun eat_mem() {
    var xs: [int] = []
    var i = 0
    while (i < 10_000) {
        push(xs, i)
        i = i + 1
    }
}
fun main() {
    eat_mem()
}
"#;
    let (_, err, code, _) = run_ks(mem_fail);
    assert_eq!(code, 1, "expected exit code 1, stderr: {err}");
    assert!(
        err.contains("memory limit exceeded") && err.contains("eat_mem"),
        "unexpected memory error: {err}"
    );

    // 4. Nested tighten-only: inner cannot raise outer's step limit, and helper inherits budget.
    let nested_fail = r#"
fun helper_loop(n: int) {
    var i = 0
    while (i < n) {
        i = i + 1
    }
}
@limit(steps: 50_000)
fun inner_loose() {
    helper_loop(100)
}
@limit(steps: 20)
fun outer_tight() {
    inner_loose()
}
fun main() {
    outer_tight()
}
"#;
    let (_, err, code, _) = run_ks(nested_fail);
    assert_eq!(code, 1, "expected exit code 1, stderr: {err}");
    assert!(
        err.contains("step limit exceeded") && err.contains("outer_tight"),
        "expected outer_tight to enforce tighter limit, got: {err}"
    );
}

#[test]
fn e2e_m5_resource_contract_compile_errors() {
    let cases = [
        ("@limit()\nfun main() {}\n", "at least one"),
        ("@limit(steps: 0)\nfun main() {}\n", "positive"),
        ("@limit(steps: 64MB)\nfun main() {}\n", "not a byte size"),
        (
            "@limit(unknown: 1)\nfun main() {}\n",
            "unknown '@limit' argument",
        ),
        (
            "@limit(steps: 10)\nstruct A { x: int }\nfun main() {}\n",
            "only allowed on functions",
        ),
    ];
    for (src, expected) in cases {
        let (_, err, code, _) = run_ks(src);
        assert_eq!(code, 1, "expected compile error for:\n{src}\nstderr: {err}");
        assert!(
            err.contains(expected),
            "expected '{expected}' in stderr for:\n{src}\ngot:\n{err}"
        );
    }
}

#[test]
fn e2e_m5_permissions_allow_prefix_traversal_and_nesting() {
    let dir = std::env::temp_dir().join(format!("krell_perm_{}", std::process::id()));
    let data_dir = dir.join("data");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&data_dir).unwrap();
    let ok_file = data_dir.join("hello.txt");
    let secret_file = dir.join("secret.txt");
    fs::write(&ok_file, "safe").unwrap();
    fs::write(&secret_file, "nope").unwrap();

    let data_prefix = data_dir.to_string_lossy().replace('\\', "/") + "/";
    let ok_path = ok_file.to_string_lossy().replace('\\', "/");
    let trav_path = format!("{data_prefix}../secret.txt");
    let write_path = format!("{data_prefix}out.txt");

    let src = format!(
        r#"
@allow(fs.read: true, fs.write: true)
fun inner_try_write(p: string) -> ! {{
    try write_file(p, "blocked")
}}

@allow(fs.read: "{data_prefix}", net: false)
fun sandboxed() -> ! {{
    let content = try read_file("{ok_path}")
    say(content)

    let trav = read_file("{trav_path}") or "denied-traversal"
    say(trav)

    write_file("{write_path}", "no") catch err {{
        say("denied-write")
    }}

    inner_try_write("{write_path}") catch err {{
        say("denied-nested-write")
    }}
}}

fun main() -> ! {{
    try sandboxed()
}}
"#
    );

    let (out, err, code, _) = run_ks(&src);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "safe\ndenied-traversal\ndenied-write\ndenied-nested-write\n"
    );
}

#[test]
fn e2e_m5_permission_compile_errors() {
    let cases = [
        ("@allow()\nfun main() {}\n", "at least one permission"),
        ("@allow(fs.read: \"\")\nfun main() {}\n", "cannot be empty"),
        (
            "@allow(net: \"yes\")\nfun main() {}\n",
            "must be 'true' or 'false'",
        ),
        (
            "@allow(foo: true)\nfun main() {}\n",
            "unknown '@allow' argument",
        ),
        (
            "@allow(net: false)\n@allow(fs.read: true)\nfun main() {}\n",
            "duplicate '@allow'",
        ),
    ];
    for (src, expected) in cases {
        let (_, err, code, _) = run_ks(src);
        assert_eq!(code, 1, "expected compile error for:\n{src}\nstderr: {err}");
        assert!(
            err.contains(expected),
            "expected '{expected}' in stderr for:\n{src}\ngot:\n{err}"
        );
    }
}

#[test]
fn e2e_m6_pub_visibility_and_collect_cycles() {
    // 1. pub visibility: public items work, private items error clearly.
    let dir = std::env::temp_dir().join(format!("krell_m6_pub_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let lib_file = dir.join("secret_lib.krl");
    let ok_main = dir.join("main_ok.krl");
    let bad_main = dir.join("main_bad.krl");

    fs::write(
        &lib_file,
        r#"
fun internal_double(x: int) -> int {
    return x * 2
}
pub fun public_calc(x: int) -> int {
    return internal_double(x) + 1
}
"#,
    )
    .unwrap();
    fs::write(
        &ok_main,
        r#"
import "secret_lib.krl"
fun main() {
    say(secret_lib.public_calc(5))
}
"#,
    )
    .unwrap();
    fs::write(
        &bad_main,
        r#"
import "secret_lib.krl"
fun main() {
    say(secret_lib.internal_double(5))
}
"#,
    )
    .unwrap();

    let out_ok = Command::new(krell_bin())
        .env("KRELL_CHECK_LEAKS", "1")
        .args(["run", ok_main.to_str().unwrap()])
        .output()
        .expect("run ok_main");
    assert_eq!(
        out_ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_ok.stdout).trim(), "11");

    let out_bad = Command::new(krell_bin())
        .args(["check", bad_main.to_str().unwrap()])
        .output()
        .expect("check bad_main");
    assert_eq!(out_bad.status.code(), Some(1));
    let bad_err = String::from_utf8_lossy(&out_bad.stderr);
    assert!(
        bad_err.contains("is private"),
        "expected private error, got: {bad_err}"
    );
    let _ = fs::remove_dir_all(&dir);

    // 2. collect_cycles() frees unreachable struct/array cycle so KRELL_CHECK_LEAKS=1 passes!
    let cyc_src = r#"
struct Node {
    children: [Node],
}
fun make_cycle() {
    let a = Node { children: [] }
    let b = Node { children: [] }
    push(a.children, b)
    push(b.children, a)
}
fun main() {
    make_cycle()
    let freed = collect_cycles()
    say(freed)
}
"#;
    let (out, err, code, _) = run_ks(cyc_src);
    assert_eq!(code, 0, "collect_cycles stderr: {err}");
    assert_eq!(out.trim(), "4"); // 2 Node structs + 2 children arrays
}

#[test]
fn e2e_m7_os_and_dir_builtins() {
    let base = std::env::temp_dir().join(format!("krell_m7_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let base_s = base.to_string_lossy().replace('\\', "/");

    let src = format!(
        r#"
@allow(fs.read: "{base_s}/", fs.write: false)
fun readonly_delete(p: string) -> ! {{
    try delete_file(p)
}}

fun main() -> ! {{
    let argv = args()
    say(len(argv) >= 1)

    let missing = env("KRELL_DEFINITELY_UNSET_XYZ_123") or "unset"
    say(missing)

    let t0 = time_ms()
    sleep(5)
    let t1 = time_ms()
    say(t1 >= t0)

    let d = "{base_s}/sub"
    try make_dir(d)
    try write_file(d + "/b.txt", "b")
    try write_file(d + "/a.txt", "a")
    let entries = try list_dir(d)
    say(entries)

    readonly_delete(d + "/a.txt") catch err {{
        say("denied-delete")
    }}

    try delete_file(d + "/a.txt")
    say(try list_dir(d))
}}
"#
    );

    let (out, err, code, _) = run_ks(&src);
    let _ = fs::remove_dir_all(&base);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "true\nunset\ntrue\n[\"a.txt\", \"b.txt\"]\ndenied-delete\n[\"b.txt\"]\n"
    );
}

#[test]
fn e2e_m7_http_get_post_and_net_permission() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = sock.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..n]);
                let s = String::from_utf8_lossy(&data);
                if let Some(hdr_end) = s.find("\r\n\r\n") {
                    let headers = &s[..hdr_end];
                    let body_start = hdr_end + 4;
                    let content_len = headers
                        .lines()
                        .find_map(|l| {
                            let lower = l.to_ascii_lowercase();
                            lower
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if data.len() >= body_start + content_len {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&data);
            let resp_body = if req.starts_with("POST ") {
                req.split("\r\n\r\n").nth(1).unwrap_or("").to_string()
            } else {
                "hello-http".to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = sock.write_all(resp.as_bytes());
            let _ = sock.flush();
            let _ = sock.shutdown(std::net::Shutdown::Write);
        }
    });

    let src = format!(
        r#"
@allow(net: false)
fun blocked(url: string) -> string ! {{
    return try http_get(url)
}}

@allow(net: true)
fun allowed(url: string) -> ! {{
    let g = try http_get(url)
    say(g)
    let p = try http_post(url, "ping")
    say(p)
}}

fun main() -> ! {{
    let url = "http://127.0.0.1:{port}/test"
    let b = blocked(url) or "denied-net"
    say(b)
    try allowed(url)
}}
"#
    );

    let (out, err, code, _) = run_ks(&src);
    let _ = srv.join();
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "denied-net\nhello-http\nping\n");
}

#[test]
fn e2e_m8_krell_fmt_and_check() {
    let file = std::env::temp_dir().join(format!("krell_fmt_{}.krl", std::process::id()));
    fs::write(&file, "fun main() {\nlet x = 1\nsay(x)\n}\n").unwrap();

    // --check fails on unformatted file.
    let c1 = Command::new(krell_bin())
        .args(["fmt", "--check", file.to_str().unwrap()])
        .output()
        .expect("run fmt --check");
    assert_eq!(c1.status.code(), Some(1));

    // fmt rewrites in place.
    let f = Command::new(krell_bin())
        .args(["fmt", file.to_str().unwrap()])
        .output()
        .expect("run fmt");
    assert_eq!(f.status.code(), Some(0));
    let got = fs::read_to_string(&file).unwrap();
    assert_eq!(got, "fun main() {\n    let x = 1\n    say(x)\n}\n");

    // --check now passes.
    let c2 = Command::new(krell_bin())
        .args(["fmt", "--check", file.to_str().unwrap()])
        .output()
        .expect("run fmt --check 2");
    assert_eq!(c2.status.code(), Some(0));

    let _ = fs::remove_file(&file);
}

#[test]
fn e2e_m8_runtime_stack_trace() {
    let src = r#"
fun divide(a: int, b: int) -> int {
    return a / b
}
fun calc(x: int) -> int {
    return divide(x, 0)
}
fun main() {
    say(calc(10))
}
"#;
    let (_, err, code, _) = run_ks(src);
    assert_eq!(code, 1, "expected exit code 1, stderr: {err}");
    assert!(err.contains("division by zero"), "stderr: {err}");
    assert!(err.contains("stack trace:"), "stderr: {err}");
    let p_div = err.find("at divide").expect("missing divide frame");
    let p_calc = err.find("at calc").expect("missing calc frame");
    let p_main = err.find("at main").expect("missing main frame");
    assert!(
        p_div < p_calc && p_calc < p_main,
        "wrong trace order:\n{err}"
    );
}

#[test]
fn e2e_m8_lsp_diagnostics() {
    use std::io::Write;
    use std::process::Stdio;

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    let mut child = Command::new(krell_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn krell lsp");

    let mut stdin = child.stdin.take().unwrap();
    let payload = [
        frame(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
        frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///demo.krl","text":"fun main() { let x: int = \"bad\" }"}}}"#,
        ),
        frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///demo.krl"},"contentChanges":[{"text":"fun main() { say(42) }"}]}}"#,
        ),
        frame(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#),
        frame(r#"{"jsonrpc":"2.0","method":"exit"}"#),
    ]
    .concat();
    stdin.write_all(payload.as_bytes()).unwrap();
    drop(stdin);

    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("krell-lsp"), "stdout: {stdout}");
    assert!(stdout.contains("\"severity\":1"), "stdout: {stdout}");
    assert!(stdout.contains("\"diagnostics\":[]"), "stdout: {stdout}");
}

#[test]
fn e2e_m9_spawn_and_join_threads() {
    let src = r#"
fun worker_a() {
    var xs = [1, 2, 3]
    push(xs, 4)
    say("worker-a:" + str(len(xs)))
}
fun worker_b() {
    say("worker-b:ok")
}
fun main() {
    let t1 = spawn(worker_a)
    let t2 = spawn(worker_b)
    join(t1)
    join(t2)
    say("done")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("worker-a:4"), "stdout: {out}");
    assert!(out.contains("worker-b:ok"), "stdout: {out}");
    assert!(out.contains("done"), "stdout: {out}");
}

#[test]
fn e2e_fstring_interpolation() {
    let src = r#"
fun main() {
    let name = "Jojin"
    let n = 42
    let ok = true
    say(f"hi {name}, {n + 1}, {ok}, {{braces}}")
    say(f"greet: {'നമസ്കാരം'}")
}
"#;
    let src_valid = src.replace("'നമസ്കാരം'", "\"നമസ്കാരം\"");
    let (out, err, code, _) = run_ks(&src_valid);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        out.contains("hi Jojin, 43, true, {braces}"),
        "stdout: {out}"
    );
    assert!(out.contains("greet: നമസ്കാരം"), "stdout: {out}");
}

#[test]
fn e2e_enums_and_match() {
    let src = r#"
enum Color {
    Red
    Green
    Blue
}

fun describe(c: Color) -> string {
    match c {
        Color.Red => return "red"
        Color.Green => return "green"
        _ => return "other"
    }
}

fun main() {
    let c = Color.Green
    say(describe(c))
    say(describe(Color.Blue))
    say(c == Color.Green)
    match 2 {
        1 => say("one")
        2 => say("two")
        _ => say("many")
    }
    match "hi" {
        "bye" => say("bad")
        "hi" => say("matched-str")
        _ => say("none")
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("green"), "stdout: {out}");
    assert!(out.contains("other"), "stdout: {out}");
    assert!(out.contains("true"), "stdout: {out}");
    assert!(out.contains("two"), "stdout: {out}");
    assert!(out.contains("matched-str"), "stdout: {out}");
}

#[test]
fn e2e_http_serve_and_net_permission() {
    // Pick a free ephemeral port and immediately drop the probe listener.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe");
        l.local_addr().unwrap().port()
    };
    let src = format!(
        r#"
@allow(net: false)
fun blocked() -> ! {{
    try http_serve("127.0.0.1:{port}", "nope", 1)
}}

@allow(net: true)
fun server() {{
    http_serve("127.0.0.1:{port}", "hello-from-krell-server", 1) catch err {{
        say("srv-err:" + err)
    }}
}}

@allow(net: true)
fun main() -> ! {{
    let err_msg = "ok"
    blocked() catch e {{
        say("blocked-ok")
    }}
    let t = spawn(server)
    sleep(150)
    let resp = try http_get("http://127.0.0.1:{port}/")
    say(resp)
    join(t)
}}
"#
    );
    let (out, err, code, _) = run_ks(&src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("blocked-ok"), "stdout: {out}");
    assert!(out.contains("hello-from-krell-server"), "stdout: {out}");
}

#[test]
fn e2e_int_add_sub_mul_overflow() {
    for expr in [
        "9223372036854775807 + 1",
        "(0 - 9223372036854775807 - 1) - 1",
        "9223372036854775807 * 2",
    ] {
        let src = format!("fun main() {{\n    say({expr})\n}}\n");
        let (_out, err, code, _) = run_ks(&src);
        assert_eq!(code, 1, "expected exit 1 for {expr}, stderr: {err}");
        assert!(
            err.to_ascii_lowercase().contains("overflow"),
            "expected overflow error for {expr}, got: {err}"
        );
        assert!(
            !err.to_ascii_lowercase().contains("division"),
            "overflow error for {expr} should not say 'division', got: {err}"
        );
        assert!(
            err.contains(":2"),
            "expected line 2 in overflow error for {expr}, got: {err}"
        );
        assert!(
            err.contains(".krl"),
            "expected filename in overflow error for {expr}, got: {err}"
        );
    }
}

#[test]
fn e2e_regex_attacks_malayalam_and_step_limit() {
    // 1. Catastrophic/many-star patterns, long input, and Malayalam must not hang or crash.
    let src = r#"
fun main() {
    let long_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    say(regex_match("(a*)*b", long_a))
    say(regex_match("a*a*a*a*a*a*a*a*b", long_a))
    say(regex_match("നമ.+ം", "പറയൂ നമസ്കാരം കൂട്ടുകാരാ"))
    say(regex_replace("നമസ്കാരം", "നമസ്കാരം ലോകം", "Hello"))
    let many_stars = "a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*b"
    say(regex_replace(many_stars, long_a, "X"))
}
"#;
    let (out, err, code, dur) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(dur.as_secs() < 15, "regex took too long: {dur:?}");
    assert!(out.contains("false"), "stdout: {out}");
    assert!(out.contains("true"), "stdout: {out}");
    assert!(out.contains("Hello ലോകം"), "stdout: {out}");

    // 2. @limit(steps) MUST count regex work and terminate cleanly.
    let limited = r#"
@limit(steps: 50)
fun main() {
    let long_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    say(regex_match("a*a*a*a*a*a*b", long_a))
}
"#;
    let (_out, err, code, _) = run_ks(limited);
    assert_eq!(code, 1, "expected step limit exit 1, stderr: {err}");
    assert!(
        err.to_ascii_lowercase().contains("step limit"),
        "expected step limit error from regex, got: {err}"
    );
}

#[test]
fn e2e_csv_parse_attacks() {
    let src = r#"
fun main() {
    // Broken / unclosed quotes must not crash or hang.
    let r1 = csv_parse("\"unclosed")
    say(len(r1))
    let r2 = csv_parse("a,\"b\nc")
    say(len(r2))
    let r3 = csv_parse("\"\"\"onlyquotes")
    say(len(r3))
    let r4 = csv_parse("")
    say(len(r4))
    // Huge input (5000 rows) must complete cleanly with zero leaks.
    var big = ""
    var i = 0
    while (i < 5000) {
        big = big + "row,val\n"
        i = i + 1
    }
    let rows = csv_parse(big)
    say(len(rows))
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("5000"), "stdout: {out}");
}

#[test]
fn e2e_csv_parse_and_regex() {
    let src = r##"
fun main() {
    let rows = csv_parse("name,note\nAda,\"hi, world\"\nBob,\"a\"\"b\"")
    say(len(rows))
    say(rows[1][0] + ":" + rows[1][1])
    say(rows[2][1])
    say(regex_match("^abc\\d+$", "abc123"))
    say(regex_match("^abc\\d+$", "abcXYZ"))
    say(regex_replace("\\d+", "a12b34c", "#"))
}
"##;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("3"), "stdout: {out}");
    assert!(out.contains("Ada:hi, world"), "stdout: {out}");
    assert!(out.contains("a\"b"), "stdout: {out}");
    assert!(out.contains("true"), "stdout: {out}");
    assert!(out.contains("false"), "stdout: {out}");
    assert!(out.contains("a#b#c"), "stdout: {out}");
}

#[test]
fn e2e_manifest_path_dependency_import() {
    let base = std::env::temp_dir().join(format!("krell_dep_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let dep = base.join("greeter");
    let app = base.join("app");
    fs::create_dir_all(&dep).unwrap();
    fs::create_dir_all(&app).unwrap();
    fs::write(
        dep.join("lib.krl"),
        "pub fun hello(name: string) -> string {\n    return \"hi \" + name\n}\n",
    )
    .unwrap();
    fs::write(
        app.join("krell.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.krl\"\n\n[dependencies]\ngreeter = { path = \"../greeter\" }\n",
    )
    .unwrap();
    fs::write(
        app.join("main.krl"),
        "import \"greeter\"\nfun main() {\n    say(greeter.hello(\"Krell\"))\n}\n",
    )
    .unwrap();
    let out = Command::new(krell_bin())
        .current_dir(&app)
        .env("KRELL_CHECK_LEAKS", "1")
        .arg("run")
        .output()
        .expect("run krell with manifest dep");
    let _ = fs::remove_dir_all(&base);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("hi Krell"), "stdout: {stdout}");
}

#[test]
fn e2e_struct_methods_impl() {
    let src = r#"
struct Point {
    x: int,
    y: int
}

impl Point {
    fun manhattan(p: Point, dx: int) -> int {
        return abs(p.x + dx) + abs(p.y)
    }

    fun move_by(p: Point, dx: int, dy: int) {
        p.x = p.x + dx
        p.y = p.y + dy
    }
}

fun main() {
    let p = Point { x: 3, y: 4 }
    say(p.manhattan(2))
    p.move_by(7, -1)
    say(f"({p.x}, {p.y})")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "9\n(10, 3)\n");
}

#[test]
fn e2e_lambdas_map_and_filter() {
    let src = r#"
fun triple(n: int) -> int {
    return n * 3
}

fun main() {
    let nums = [1, 2, 3, 4, 5]
    let doubled = map(nums, fun(x: int) -> int { return x * 2 })
    let evens = filter(nums, fun(x: int) -> bool { return x % 2 == 0 })
    let tripled = map(nums, triple)
    say(doubled)
    say(evens)
    say(tripled)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(
        out.replace("\r\n", "\n"),
        "[2, 4, 6, 8, 10]\n[2, 4]\n[3, 6, 9, 12, 15]\n"
    );
}

#[test]
fn e2e_enum_methods_and_self_shorthand() {
    let src = r#"
struct Counter {
    val: int
}

impl Counter {
    fun add(self, n: int) {
        self.val = self.val + n
    }

    fun get(self) -> int {
        return self.val
    }
}

enum Light {
    Red
    Green
}

impl Light {
    fun label(self) -> string {
        match self {
            Light.Red => return "stop"
            Light.Green => return "go"
        }
    }
}

fun main() {
    let c = Counter { val: 10 }
    c.add(5)
    say(c.get())
    let l = Light.Green
    say(l.label())
    say(Light.Red.label())
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "15\ngo\nstop\n");
}

#[test]
fn e2e_reduce_and_spawn_lambda() {
    let src = r#"
fun main() {
    let nums = [1, 2, 3, 4, 5]
    let sum = reduce(nums, 0, fun(acc: int, x: int) -> int { return acc + x })
    say(sum)
    let t = spawn(fun() {
        say("from inline thread")
    })
    join(t)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("15"), "stdout: {out}");
    assert!(out.contains("from inline thread"), "stdout: {out}");
}

#[test]
fn e2e_closure_capture_map_filter_reduce() {
    let src = r#"
fun main() {
    let factor = 3
    let min_val = 6
    let nums = [1, 2, 3, 4]
    let scaled = map(nums, fun(x: int) -> int { return x * factor })
    let big = filter(scaled, fun(x: int) -> bool { return x >= min_val })
    let bonus = 10
    let total = reduce(big, 0, fun(acc: int, x: int) -> int { return acc + x + bonus })
    say(scaled)
    say(big)
    say(total)
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out.replace("\r\n", "\n"), "[3, 6, 9, 12]\n[6, 9, 12]\n57\n");
}

#[test]
fn e2e_derive_json_roundtrip_nested_and_errors() {
    let src = r#"
@derive(json)
struct Address {
    city: string,
    pin: int
}

@derive(json)
struct User {
    name: string,
    age: int,
    score: float,
    active: bool,
    addr: Address
}

fun main() -> ! {
    let u = User {
        name: "Ada",
        age: 30,
        score: 9.5,
        active: true,
        addr: Address { city: "Kochi", pin: 682001 }
    }
    let j = try u.to_json()
    let raw = json_stringify(j)
    let parsed = try json_parse(raw)
    let back = try User_from_json(parsed)
    say(f"{back.name}:{back.age}:{back.active}:{back.addr.city}:{back.addr.pin}")

    let missing = try json_parse("{\"name\":\"Bob\"}")
    let _bad = User_from_json(missing) catch err {
        say(f"missing_err={err}")
        return
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("Ada:30:true:Kochi:682001"), "stdout: {out}");
    assert!(out.contains("missing_err="), "stdout: {out}");
}

#[test]
fn e2e_scoped_concurrency_scope_race_timeout_and_contracts() {
    let src = r#"
fun slow_worker() {
    sleep(40)
    say("slow_done")
}

fun fast_worker() {
    sleep(5)
    say("fast_done")
}

@allow(fs.read: false)
fun restricted_scope() {
    scope(fun() {
        let _r = race(fun() {
            let _x = read_file("nope.txt") catch err {
                say(f"denied={err}")
                return
            }
        }, fun() {
            say("ok_branch")
        })
    })
}

fun main() -> ! {
    scope(fun() {
        let t = spawn(slow_worker)
        let early = join_timeout(t, 5) or false
        say(f"early={early}")
        let _bad = join_timeout(t, -1) catch err {
            say(f"neg_err={err}")
            return
        }
    })
    let winner = race(slow_worker, fast_worker)
    say(f"winner={winner}")
    restricted_scope()
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("early=false"), "stdout: {out}");
    assert!(out.contains("slow_done"), "stdout: {out}");
    assert!(out.contains("fast_done"), "stdout: {out}");
    assert!(out.contains("winner=1"), "stdout: {out}");
    assert!(out.contains("denied=permission denied"), "stdout: {out}");
}

#[test]
fn e2e_test_scoped_mocks_respect_allow_and_fail_outside_test_mode() {
    let src = r#"
@allow(fs.read: false)
fun denied_fs() {
    let _f = read_file("virtual/cfg.txt") catch err {
        say(f"fs_denied={err}")
        return
    }
}

@allow(net: false)
fun denied_net() {
    let _h = http_get("http://mock.local/data") catch err {
        say(f"net_denied={err}")
        return
    }
}

fun main() -> ! {
    mock_fs("virtual/cfg.txt", "v1")
    mock_http("http://mock.local/data", "offline-ok")
    say(f"exists={file_exists("virtual/cfg.txt")}")
    let before = try read_file("virtual/cfg.txt")
    try write_file("virtual/cfg.txt", "v2")
    try append_file("virtual/cfg.txt", "+extra")
    let after = try read_file("virtual/cfg.txt")
    let resp = try http_get("http://mock.local/data")
    let post = try http_post("http://mock.local/data", "body")
    say(f"before={before} after={after} resp={resp} post={post}")
    denied_fs()
    denied_net()
    mock_reset()
}
"#;
    // 1. Outside KRELL_TEST_MODE, mock_fs MUST fail cleanly.
    let (_out, err_no_test, code_no_test, _) = run_ks(src);
    assert_ne!(code_no_test, 0, "mock_fs must fail outside test mode");
    assert!(
        err_no_test.contains("only available inside `krell test` runs"),
        "stderr: {err_no_test}"
    );

    // 2. Via `krell test`, mocks work offline, leak zero objects, and still enforce @allow.
    let dir = std::env::temp_dir().join(format!("krell_mock_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let test_file = dir.join("mock_e2e_test.krl");
    std::fs::write(&test_file, src).unwrap();

    let exe = env!("CARGO_BIN_EXE_krell");
    let out = std::process::Command::new(exe)
        .args(["test", test_file.to_str().unwrap()])
        .output()
        .expect("run krell test");
    let _ = std::fs::remove_dir_all(&dir);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "krell test failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("PASS"), "stdout: {stdout}");
}

#[test]
fn e2e_property_testing_generators_shrinking_and_json_report() {
    let dir = std::env::temp_dir().join(format!("krell_prop_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Passing property test with all generators (zero leaks).
    let pass_src = r#"
fun main() {
    prop_seed(77)
    let n = prop_int(-10, 10)
    let f = prop_float(0.0, 1.0)
    let b = prop_bool()
    let s = prop_string(8)
    let xs = prop_int_array(5, 0, 9)
    let ok = prop_check_int("add_zero", 50, -100, 100, fun(x: int) -> bool {
        return x + 0 == x
    })
    if !ok {
        say("unexpected failure")
    }
    say(f"n={n} f={f} b={b} slen={len(s)} xlen={len(xs)}")
}
"#;
    let pass_file = dir.join("prop_pass_test.krl");
    std::fs::write(&pass_file, pass_src).unwrap();

    // 2. Failing property test that shrinks to counterexample=10 and reports in --json.
    let fail_src = r#"
fun lt_ten(x: int) -> bool {
    return x < 10
}

fun main() -> ! {
    let ok = prop_check_int("lt_ten", 200, 0, 100, lt_ten)
    if !ok {
        fail "property failed"
    }
}
"#;
    let fail_file = dir.join("prop_fail_test.krl");
    std::fs::write(&fail_file, fail_src).unwrap();

    let exe = env!("CARGO_BIN_EXE_krell");

    let p_out = std::process::Command::new(exe)
        .args([
            "test",
            pass_file.to_str().unwrap(),
            "--json",
            "--seed",
            "77",
        ])
        .output()
        .expect("run krell test pass");
    let p_stdout = String::from_utf8_lossy(&p_out.stdout);
    let p_stderr = String::from_utf8_lossy(&p_out.stderr);
    assert!(
        p_out.status.success(),
        "pass failed:\nstdout: {p_stdout}\nstderr: {p_stderr}"
    );
    assert!(p_stdout.contains("\"passed\":1"), "stdout: {p_stdout}");
    assert!(p_stdout.contains("\"seed\":77"), "stdout: {p_stdout}");

    let f_out = std::process::Command::new(exe)
        .args([
            "test",
            fail_file.to_str().unwrap(),
            "--json",
            "--seed",
            "42",
        ])
        .output()
        .expect("run krell test fail");
    let f_stdout = String::from_utf8_lossy(&f_out.stdout);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!f_out.status.success(), "expected failure status");
    assert!(f_stdout.contains("\"failed\":1"), "stdout: {f_stdout}");
    assert!(
        f_stdout.contains("\"name\":\"lt_ten\""),
        "stdout: {f_stdout}"
    );
    assert!(f_stdout.contains("\"seed\":\"42\""), "stdout: {f_stdout}");
    assert!(
        f_stdout.contains("\"counterexample\":\"10\""),
        "stdout: {f_stdout}"
    );
}

#[test]
fn e2e_extern_c_ffi_strlen_llabs_and_fabs() {
    let src = r#"
extern "C" fun strlen(s: string) -> int
extern "C" fun llabs(x: int) -> int
extern "C" fun fabs(x: float) -> float

fun main() {
    let n = strlen("hello krell")
    let a = llabs(-1234567890)
    let f = fabs(-3.5)
    say(f"n={n} a={a} f={f}")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("n=11"), "stdout: {out}");
    assert!(out.contains("a=1234567890"), "stdout: {out}");
    assert!(out.contains("f=3.5"), "stdout: {out}");
}

#[test]
fn e2e_extern_c_link_custom_lib_and_opaque_ptr() {
    let dir = std::env::temp_dir().join(format!("krell_ffi_link_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Build a tiny C-ABI static library using rustc (works on Windows, Linux, and macOS).
    let lib_rs = dir.join("krelltinyffi.rs");
    std::fs::write(
        &lib_rs,
        r#"
#[no_mangle]
pub extern "C" fn tiny_box_new(v: i64) -> *mut i64 {
    Box::into_raw(Box::new(v))
}
#[no_mangle]
pub unsafe extern "C" fn tiny_box_get(p: *mut i64) -> i64 {
    if p.is_null() { 0 } else { *p }
}
#[no_mangle]
pub unsafe extern "C" fn tiny_box_free(p: *mut i64) {
    if !p.is_null() { drop(Box::from_raw(p)); }
}
"#,
    )
    .unwrap();
    let static_lib = if cfg!(all(windows, target_env = "msvc")) {
        dir.join("krelltinyffi.lib")
    } else {
        dir.join("libkrelltinyffi.a")
    };
    let rc = std::process::Command::new("rustc")
        .args([
            "--crate-type=staticlib",
            "-O",
            lib_rs.to_str().unwrap(),
            "-o",
            static_lib.to_str().unwrap(),
        ])
        .output()
        .expect("compile tiny C-ABI staticlib");
    assert!(
        rc.status.success(),
        "rustc staticlib failed: {}",
        String::from_utf8_lossy(&rc.stderr)
    );

    let krl = dir.join("main.krl");
    std::fs::write(
        &krl,
        r#"
extern "C" fun tiny_box_new(v: int) -> ptr
extern "C" fun tiny_box_get(p: ptr) -> int
extern "C" fun tiny_box_free(p: ptr)

fun main() {
    let h = tiny_box_new(777)
    let got = tiny_box_get(h)
    tiny_box_free(h)
    say(f"box={got}")
}
"#,
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_krell");
    let run = std::process::Command::new(exe)
        .args([
            "run",
            krl.to_str().unwrap(),
            "--link",
            "krelltinyffi",
            "--link-path",
            dir.to_str().unwrap(),
        ])
        .env("KRELL_CHECK_LEAKS", "1")
        .output()
        .expect("run krell with --link");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "krell run --link failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("box=777"), "stdout: {stdout}");

    // Missing library produces a clear error with a hint.
    let bad = std::process::Command::new(exe)
        .args([
            "build",
            krl.to_str().unwrap(),
            "-o",
            dir.join("bad_out.exe").to_str().unwrap(),
            "--link",
            "definitely_missing_krell_lib_xyz",
        ])
        .output()
        .expect("run krell with missing --link");
    let bad_err = String::from_utf8_lossy(&bad.stderr);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!bad.status.success(), "expected failure for missing lib");
    assert!(
        bad_err.contains("missing linked library") || bad_err.contains("--link"),
        "stderr: {bad_err}"
    );
}

#[test]
fn e2e_monomorphized_generic_functions_and_leaks() {
    let src = r#"
fun id[T](x: T) -> T {
    return x
}

fun wrap[T](x: T) -> T {
    return id(x)
}

fun first[A, B](a: A, b: B) -> A {
    return a
}

fun guard[T](x: T, ok: bool) -> T ! {
    if !ok {
        fail "guarded error"
    }
    return x
}

fun main() -> ! {
    let n = id(42)
    let f = id(2.5)
    let b = id(true)
    let s = wrap("hello generics")
    let xs = id([1, 2, 3])
    let nested = id(first(10, "ignored"))
    let g_ok = try guard(s, true)
    say(f"{n}:{f}:{b}:{len(xs)}:{nested}:{g_ok}")

    let _g_err = guard("leak check", false) catch err {
        say(f"caught={err}")
        return
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        out.contains("42:2.5:true:3:10:hello generics"),
        "stdout: {out}"
    );
    assert!(out.contains("caught=guarded error"), "stdout: {out}");
}

#[test]
fn e2e_http_stream_live_sse_and_leaks() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind sse test server");
    let addr = listener.local_addr().expect("sse addr");
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            // Read request headers + body so Windows Winsock never sends TCP RST (os error 10053)
            // due to unread bytes left in the receive buffer on close.
            let mut req = Vec::new();
            let mut chunk = [0u8; 512];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                req.extend_from_slice(&chunk[..n]);
                if expected_total.is_none() {
                    if let Some(hdr_end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_text = String::from_utf8_lossy(&req[..hdr_end]);
                        let content_len = hdr_text
                            .lines()
                            .find_map(|l| {
                                let lower = l.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        expected_total = Some(hdr_end + 4 + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if req.len() >= total {
                        break;
                    }
                }
            }
            let req_text = String::from_utf8_lossy(&req);
            assert!(
                req_text.starts_with("POST /sse "),
                "unexpected request: {req_text}"
            );
            let body = "data: alpha\n\ndata: beta\n\ndata: [DONE]\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
    });

    let src = format!(
        r#"
fun main() -> ! {{
    let h = try http_stream_open("POST", "http://{addr}/sse", "{{\"stream\":true}}")
    var events = 0
    var blanks = 0
    while true {{
        let line = try http_stream_next(h)
        if line == "" {{
            break
        }}
        if line == "\n" {{
            blanks = blanks + 1
        }} else {{
            events = events + 1
            say(line)
        }}
    }}
    http_stream_close(h)
    say(f"events={{events}},blanks={{blanks}}")
}}
"#
    );
    let (out, err, code, _) = run_ks(&src);
    let _ = server.join();
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("data: alpha"), "stdout: {out}");
    assert!(out.contains("data: beta"), "stdout: {out}");
    assert!(out.contains("data: [DONE]"), "stdout: {out}");
    assert!(out.contains("events=3,blanks=2"), "stdout: {out}");
}

#[test]
fn e2e_http_stream_denied_and_error_cleanup() {
    let src = r#"
@allow(net: false)
fun try_denied() -> ! {
    let _h = http_stream_open("GET", "http://127.0.0.1:9/sse", "") catch err {
        say(f"denied={err}")
        return
    }
    fail "expected permission denial"
}

fun main() -> ! {
    try try_denied()

    let _bad = http_stream_open("DELETE", "http://127.0.0.1:9/sse", "") catch err {
        say(f"bad_method={err}")
        let _closed = http_stream_next(99999) catch cerr {
            say(f"closed={cerr}")
            http_stream_close(99999)
            return
        }
        return
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("denied="), "stdout: {out}");
    assert!(out.contains("permission denied"), "stdout: {out}");
    assert!(out.contains("bad_method="), "stdout: {out}");
    assert!(out.contains("unsupported method"), "stdout: {out}");
    assert!(out.contains("closed="), "stdout: {out}");
    assert!(out.contains("invalid or closed"), "stdout: {out}");
}

#[test]
fn e2e_incremental_check_cache_hit_invalidation_and_json() {
    let dir = std::env::temp_dir().join(format!(
        "krell_check_cache_e2e_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let toml = dir.join("krell.toml");
    let lock = dir.join("krell.lock");
    let dep = dir.join("dep.krl");
    let main = dir.join("main.krl");

    std::fs::write(
        &toml,
        "[package]\nname = \"cache_demo\"\nversion = \"0.1.0\"\nentry = \"main.krl\"\n",
    )
    .unwrap();
    std::fs::write(&dep, "pub fun value() -> int { return 7 }\n").unwrap();
    std::fs::write(
        &main,
        "import \"dep.krl\" as d\nfun main() { say(d.value()) }\n",
    )
    .unwrap();

    let run_check = |extra: &[&str]| {
        let mut cmd = std::process::Command::new(krell_bin());
        cmd.arg("check").arg(&main).arg("--json");
        cmd.args(extra);
        cmd.output().expect("run krell check")
    };

    // 1. Cold check -> cached:false
    let out1 = run_check(&[]);
    let s1 = String::from_utf8_lossy(&out1.stdout);
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(
        s1.contains("\"ok\":true") && s1.contains("\"cached\":false"),
        "stdout: {s1}"
    );

    // 2. Warm check -> cached:true
    let out2 = run_check(&[]);
    let s2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(
        s2.contains("\"ok\":true") && s2.contains("\"cached\":true"),
        "stdout: {s2}"
    );

    // 3. --no-cache forces fresh check -> cached:false
    let out3 = run_check(&["--no-cache"]);
    let s3 = String::from_utf8_lossy(&out3.stdout);
    assert!(out3.status.success());
    assert!(s3.contains("\"cached\":false"), "stdout: {s3}");

    // 4. Edit imported dependency -> cache invalidated -> cached:false, then cached:true
    std::fs::write(&dep, "pub fun value() -> int { return 99 }\n").unwrap();
    let out4 = run_check(&[]);
    let s4 = String::from_utf8_lossy(&out4.stdout);
    assert!(out4.status.success());
    assert!(s4.contains("\"cached\":false"), "stdout: {s4}");
    let out5 = run_check(&[]);
    let s5 = String::from_utf8_lossy(&out5.stdout);
    assert!(out5.status.success());
    assert!(s5.contains("\"cached\":true"), "stdout: {s5}");

    // 5. Edit krell.toml / krell.lock -> cache invalidated
    std::fs::write(
        &toml,
        "[package]\nname = \"cache_demo\"\nversion = \"0.2.0\"\nentry = \"main.krl\"\n",
    )
    .unwrap();
    let out6 = run_check(&[]);
    assert!(out6.status.success());
    assert!(
        String::from_utf8_lossy(&out6.stdout).contains("\"cached\":false"),
        "expected invalidation after krell.toml change"
    );
    std::fs::write(&lock, "version = 1\n").unwrap();
    let out7 = run_check(&[]);
    assert!(out7.status.success());
    assert!(
        String::from_utf8_lossy(&out7.stdout).contains("\"cached\":false"),
        "expected invalidation after krell.lock change"
    );

    // 6. Delete imported dependency -> never serves stale cached ok:true
    std::fs::remove_file(&dep).unwrap();
    let out8 = run_check(&[]);
    assert!(
        !out8.status.success(),
        "expected failure after deleting dep.krl"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn e2e_sqlite_ffi_module_link_and_cleanup() {
    let dir = std::env::temp_dir().join(format!(
        "krell_sqlite_ffi_e2e_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Compile a tiny C-ABI shim implementing the `krell_sqlite_*` surface.
    let shim_rs = dir.join("krell_sqlite_shim.rs");
    std::fs::write(
        &shim_rs,
        r#"
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

struct FakeDb {
    row_text: CString,
    last_err: CString,
}
struct FakeStmt {
    db: *mut FakeDb,
    stepped: bool,
}

#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_open(_path: *const c_char) -> *mut c_void {
    Box::into_raw(Box::new(FakeDb {
        row_text: CString::new("hello krell").unwrap(),
        last_err: CString::new("").unwrap(),
    })) as *mut c_void
}
#[no_mangle]
pub extern "C" fn krell_sqlite_is_null(p: *mut c_void) -> c_int {
    if p.is_null() { 1 } else { 0 }
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_exec(db: *mut c_void, sql: *const c_char) -> c_int {
    if db.is_null() || sql.is_null() { return 1; }
    let s = CStr::from_ptr(sql).to_string_lossy();
    if s.contains("FAIL") {
        (*(db as *mut FakeDb)).last_err = CString::new("syntax error").unwrap();
        return 1;
    }
    0
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_prepare(db: *mut c_void, _sql: *const c_char) -> *mut c_void {
    if db.is_null() { return std::ptr::null_mut(); }
    Box::into_raw(Box::new(FakeStmt {
        db: db as *mut FakeDb,
        stepped: false,
    })) as *mut c_void
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_step(stmt: *mut c_void) -> c_int {
    if stmt.is_null() { return 1; }
    let st = &mut *(stmt as *mut FakeStmt);
    if !st.stepped {
        st.stepped = true;
        100 // SQLITE_ROW
    } else {
        101 // SQLITE_DONE
    }
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_column_text(stmt: *mut c_void, _col: c_int) -> *const c_char {
    let st = &*(stmt as *mut FakeStmt);
    (*st.db).row_text.as_ptr()
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_finalize(stmt: *mut c_void) {
    if !stmt.is_null() {
        drop(Box::from_raw(stmt as *mut FakeStmt));
    }
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_close(db: *mut c_void) {
    if !db.is_null() {
        drop(Box::from_raw(db as *mut FakeDb));
    }
}
#[no_mangle]
pub unsafe extern "C" fn krell_sqlite_errmsg(db: *mut c_void) -> *const c_char {
    if db.is_null() {
        b"null db\0".as_ptr() as *const c_char
    } else {
        (*(db as *mut FakeDb)).last_err.as_ptr()
    }
}
"#,
    )
    .unwrap();
    let static_lib = if cfg!(all(windows, target_env = "msvc")) {
        dir.join("krell_sqlite_shim.lib")
    } else {
        dir.join("libkrell_sqlite_shim.a")
    };
    let rc = std::process::Command::new("rustc")
        .args([
            "--crate-type=staticlib",
            "-O",
            shim_rs.to_str().unwrap(),
            "-o",
            static_lib.to_str().unwrap(),
        ])
        .output()
        .expect("compile fake sqlite shim");
    assert!(
        rc.status.success(),
        "rustc shim failed: {}",
        String::from_utf8_lossy(&rc.stderr)
    );

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    std::fs::copy(
        repo_root.join("examples/sqlite_ffi/sqlite.krl"),
        dir.join("sqlite.krl"),
    )
    .unwrap();
    std::fs::copy(
        repo_root.join("examples/sqlite_ffi/main.krl"),
        dir.join("main.krl"),
    )
    .unwrap();
    std::fs::write(
        dir.join("krell.toml"),
        format!(
            "[package]\nname = \"sqlite_ffi_e2e\"\nversion = \"0.1.0\"\nentry = \"main.krl\"\n\n[link]\nlibs = [\"krell_sqlite_shim\"]\npaths = [\"{}\"]\n",
            dir.to_string_lossy().replace('\\', "/")
        ),
    )
    .unwrap();

    let run = std::process::Command::new(krell_bin())
        .arg("run")
        .current_dir(&dir)
        .env("KRELL_CHECK_LEAKS", "1")
        .output()
        .expect("run sqlite_ffi example via krell.toml");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "sqlite_ffi failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("hello krell"), "stdout: {stdout}");
}

#[test]
fn e2e_build_wasm32_pure_compute_and_host_rejection() {
    let dir = std::env::temp_dir().join(format!(
        "krell_wasm32_e2e_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let src_path = dir.join("compute.krl");
    let out_wasm = dir.join("compute.wasm");
    std::fs::write(
        &src_path,
        r#"
pub fun add(a: int, b: int) -> int {
    return a + b
}

pub fun fact(n: int) -> int {
    var acc = 1
    var i = 1
    while i <= n {
        acc = acc * i
        i = i + 1
    }
    return acc
}

pub fun hyp_sq(a: float, b: float) -> float {
    return a * a + b * b
}

fun main() -> int {
    return add(2, 3)
}
"#,
    )
    .unwrap();

    let build = std::process::Command::new(krell_bin())
        .args([
            "build",
            src_path.to_str().unwrap(),
            "--target",
            "wasm32",
            "-o",
            out_wasm.to_str().unwrap(),
        ])
        .output()
        .expect("run krell build --target wasm32");
    assert!(
        build.status.success(),
        "wasm32 build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let wasm = std::fs::read(&out_wasm).expect("read emitted wasm");
    assert_eq!(
        &wasm[..8],
        &[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]
    );

    // If Node.js is available, instantiate and execute the real .wasm binary.
    if let Ok(node) = std::process::Command::new("node")
        .args([
            "-e",
            &format!(
                "const fs = require('fs'); const b = fs.readFileSync({}); WebAssembly.instantiate(b).then(m => {{ const e = m.instance.exports; if (e.main() !== 5n) process.exit(2); if (e.add(20n, 22n) !== 42n) process.exit(3); if (e.fact(5n) !== 120n) process.exit(4); if (e.hyp_sq(3, 4) !== 25) process.exit(5); console.log('WASM_OK'); }});",
                serde_json_quote(&out_wasm.to_string_lossy())
            ),
        ])
        .output()
    {
        if node.status.success() {
            assert!(
                String::from_utf8_lossy(&node.stdout).contains("WASM_OK"),
                "node stdout: {}",
                String::from_utf8_lossy(&node.stdout)
            );
        } else {
            panic!(
                "node failed validating emitted wasm (exit {:?}):\nstdout: {}\nstderr: {}",
                node.status.code(),
                String::from_utf8_lossy(&node.stdout),
                String::from_utf8_lossy(&node.stderr)
            );
        }
    }

    // Reject host-bound fs/net/thread builtins with clear errors.
    let bad_path = dir.join("bad_host.krl");
    std::fs::write(
        &bad_path,
        "fun main() -> ! {\n    let _s = try read_file(\"secret.txt\")\n}\n",
    )
    .unwrap();
    let bad = std::process::Command::new(krell_bin())
        .args(["build", bad_path.to_str().unwrap(), "--target", "wasm32"])
        .output()
        .expect("run wasm32 bad host");
    assert!(
        !bad.status.success(),
        "expected wasm32 failure for read_file"
    );
    let bad_err = String::from_utf8_lossy(&bad.stderr);
    assert!(bad_err.contains("wasm32"), "stderr: {bad_err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn e2e_security_extern_c_import_and_scope_race_mock_isolation() {
    let dir = std::env::temp_dir().join(format!(
        "krell_sec_v0111_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Imported module calling extern "C" MUST be rejected inside restricted main.
    std::fs::write(
        dir.join("ffi_helper.krl"),
        "extern \"C\" fun llabs(x: int) -> int\npub fun abs_c(v: int) -> int { return llabs(v) }\n",
    )
    .unwrap();
    let entry = dir.join("main.krl");
    std::fs::write(
        &entry,
        "import \"ffi_helper.krl\" as fh\n@allow(net: false)\nfun main() { say(fh.abs_c(-7)) }\n",
    )
    .unwrap();
    let chk = std::process::Command::new(krell_bin())
        .args(["check", entry.to_str().unwrap()])
        .output()
        .expect("check restricted import extern");
    assert!(
        !chk.status.success(),
        "expected compile error for imported extern in @allow"
    );
    let stderr = String::from_utf8_lossy(&chk.stderr);
    assert!(stderr.contains("extern"), "stderr: {stderr}");

    // 2. scope / race / http_stream_open / mock_http cannot bypass @allow(net: false).
    let scope_krl = dir.join("scope_stream_test.krl");
    std::fs::write(
        &scope_krl,
        r#"
fun try_stream_in_worker() {
    let _h = http_stream_open("GET", "http://mock.krell.test/s", "") catch err {
        if contains(err, "permission denied") {
            say("worker_denied=ok")
        } else {
            say(f"worker_unexpected={err}")
        }
        return
    }
    say("worker_BYPASSED")
}

@allow(net: false)
fun main() -> ! {
    mock_http("http://mock.krell.test/s", "data: should_never_read\n")
    scope(fun() {
        let t = spawn(try_stream_in_worker)
        join(t)
    })
    let _w = race(try_stream_in_worker, try_stream_in_worker)
    mock_reset()
}
"#,
    )
    .unwrap();
    let run = std::process::Command::new(krell_bin())
        .args(["run", scope_krl.to_str().unwrap()])
        .env("KRELL_TEST_MODE", "1")
        .env("KRELL_CHECK_LEAKS", "1")
        .output()
        .expect("run scope/race mock denial test");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let rerr = String::from_utf8_lossy(&run.stderr);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(run.status.success(), "stdout: {stdout}\nstderr: {rerr}");
    assert!(!stdout.contains("BYPASSED"), "stdout: {stdout}");
    assert_eq!(
        stdout.matches("worker_denied=ok").count(),
        3,
        "expected all 3 workers (1 scope + 2 race) denied; stdout: {stdout}"
    );
}

#[test]
fn e2e_generic_structs_and_enums_zero_leaks() {
    let src = r#"
struct Box[T] { value: T }
struct Pair[A, B] { first: A, second: B }
enum Option[T] { Some, None }

fun unbox_int(b: Box[int]) -> int {
    return b.value
}

fun main() {
    let bi: Box[int] = Box[int] { value: 42 }
    let bs: Box[string] = Box[string] { value: "krell" }
    let p: Pair[int, string] = Pair[int, string] { first: unbox_int(bi), second: bs.value }
    let opt: Option[string] = Option[string].Some
    match opt {
        Option[string].Some => say(f"{p.second}:{p.first}")
        Option[string].None => say("none")
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("krell:42"), "stdout: {out}");
}

#[test]
fn e2e_http_custom_headers_and_status() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind headers test server");
    let addr = listener.local_addr().expect("headers addr");
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req = Vec::new();
            let mut chunk = [0u8; 512];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                req.extend_from_slice(&chunk[..n]);
                if expected_total.is_none() {
                    if let Some(hdr_end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_text = String::from_utf8_lossy(&req[..hdr_end]);
                        let content_len = hdr_text
                            .lines()
                            .find_map(|l| {
                                let lower = l.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        expected_total = Some(hdr_end + 4 + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if req.len() >= total {
                        break;
                    }
                }
            }
            let req_text = String::from_utf8_lossy(&req);
            assert!(
                req_text
                    .to_ascii_lowercase()
                    .contains("authorization: bearer secret-token"),
                "missing auth header: {req_text}"
            );
            let body = "created";
            let resp = format!(
                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
    });

    let src = format!(
        r#"
fun main() -> ! {{
    let hdrs = {{ "Authorization": "Bearer secret-token", "Content-Type": "application/json" }}
    let body = try http_request_headers("POST", "http://{addr}/api", "{{\"ok\":true}}", hdrs)
    let code = http_last_status()
    say(f"status={{code}}:{{body}}")
}}
"#
    );
    let (out, err, code, _) = run_ks(&src);
    let _ = server.join();
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("status=201:created"), "stdout: {out}");
}

#[test]
fn e2e_wasm32_milestone_a_concat_array_map_alloc_and_wasi() {
    let dir = std::env::temp_dir().join(format!(
        "krell_wasm_ma_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Standalone wasm32 module exercising Concat, SetIndex/GetIndex + OOB trap, and Map (resize + tombstone).
    let mod_krl = dir.join("ma.krl");
    let mod_wasm = dir.join("ma.wasm");
    std::fs::write(
        &mod_krl,
        r#"
pub fun test_concat() -> string {
    let a = "hello "
    let b = "wasm"
    return a + b
}

pub fun test_arr_set_get(idx: int) -> int {
    let xs = [10, 20, 30]
    xs[1] = 99
    return xs[idx]
}

pub fun test_map_ops() -> int {
    let m = { "a": 1, "b": 2, "c": 3 }
    m["d"] = 4
    m["e"] = 5
    m["f"] = 6
    m["g"] = 7
    m["h"] = 8
    m["i"] = 9
    m["j"] = 10
    m["k"] = 11
    m["l"] = 12
    m["m"] = 13
    m["n"] = 14
    m["o"] = 15
    m["p"] = 16
    m["q"] = 17
    m["r"] = 18
    m["a"] = 100
    let _rm = remove(m, "b")
    let has_b = has(m, "b")
    if has_b {
        return -1
    }
    let va = m["a"] or -99
    let vm = m["r"] or -99
    let miss = m["missing"] or 7
    return va + vm + miss + len(m)
}

fun main() -> int {
    return 0
}
"#,
    )
    .unwrap();

    let build = std::process::Command::new(krell_bin())
        .args([
            "build",
            mod_krl.to_str().unwrap(),
            "--target",
            "wasm32",
            "-o",
            mod_wasm.to_str().unwrap(),
        ])
        .output()
        .expect("build ma.wasm");
    assert!(
        build.status.success(),
        "ma.wasm build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    // 2. WASI module exercising fd_write stdout via Node.js node:wasi.
    let wasi_krl = dir.join("hello_wasi.krl");
    let wasi_wasm = dir.join("hello_wasi.wasm");
    std::fs::write(
        &wasi_krl,
        r#"fun main() {
    say("hello from krell wasi")
    say(0)
    say(42)
    say(-12345)
    say(true)
    say(false)
    say(3.5)
    say(-0.25)
    say(42.0)
}
"#,
    )
    .unwrap();
    let wbuild = std::process::Command::new(krell_bin())
        .args([
            "build",
            wasi_krl.to_str().unwrap(),
            "--target",
            "wasi",
            "-o",
            wasi_wasm.to_str().unwrap(),
        ])
        .output()
        .expect("build hello_wasi.wasm");
    assert!(
        wbuild.status.success(),
        "hello_wasi.wasm build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&wbuild.stdout),
        String::from_utf8_lossy(&wbuild.stderr)
    );

    let js_path = dir.join("run_ma.mjs");
    std::fs::write(
        &js_path,
        format!(
            r#"
import fs from 'node:fs';
import {{ WASI }} from 'node:wasi';

const bytes = fs.readFileSync({});
const {{ instance }} = await WebAssembly.instantiate(bytes);
const e = instance.exports;

// Concat check
const sp = Number(e.test_concat());
const dv = new DataView(e.memory.buffer);
const slen = dv.getUint32(sp, true);
const str = new TextDecoder().decode(new Uint8Array(e.memory.buffer, sp + 4, slen));
if (str !== 'hello wasm') throw new Error('concat got: ' + JSON.stringify(str));

// Array SetIndex + GetIndex + OOB trap
if (e.test_arr_set_get(0n) !== 10n) throw new Error('arr[0]');
if (e.test_arr_set_get(1n) !== 99n) throw new Error('arr[1]');
if (e.test_arr_set_get(2n) !== 30n) throw new Error('arr[2]');
for (const bad of [-1n, 3n, 99n]) {{
  let trapped = false;
  try {{ e.test_arr_set_get(bad); }} catch {{ trapped = true; }}
  if (!trapped) throw new Error('expected OOB trap for ' + bad);
}}

// Allocator: grow past 64 KiB + reject negative / overflow
const big = e.__krell_alloc(80000);
if (big <= 0 || e.memory.buffer.byteLength < 131072) throw new Error('expected memory.grow');
for (const badsz of [-1, 0x7fffffff]) {{
  let trapped = false;
  try {{ e.__krell_alloc(badsz); }} catch {{ trapped = true; }}
  if (!trapped) throw new Error('expected alloc trap for ' + badsz);
}}

// Map (resize past 0.70, overwrite, tombstone remove, has, miss fallback, len=17)
const mres = e.test_map_ops();
if (mres !== 142n) throw new Error('map ops got: ' + mres);

// WASI stdout execution via node:wasi
const wasiBytes = fs.readFileSync({});
const wasi = new WASI({{ version: 'preview1' }});
const wmod = await WebAssembly.compile(wasiBytes);
const winst = await WebAssembly.instantiate(wmod, wasi.getImportObject());
wasi.start(winst);
console.log('MILESTONE_A_OK');
"#,
            serde_json_quote(&mod_wasm.to_string_lossy()),
            serde_json_quote(&wasi_wasm.to_string_lossy())
        ),
    )
    .unwrap();

    if let Ok(node) = std::process::Command::new("node").arg(&js_path).output() {
        let out = String::from_utf8_lossy(&node.stdout);
        let err = String::from_utf8_lossy(&node.stderr);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            node.status.success(),
            "node Milestone A failed:\nstdout: {out}\nstderr: {err}"
        );
        assert!(out.contains("hello from krell wasi"), "stdout: {out}");
        assert!(out.contains("\n0\n42\n-12345\n"), "stdout: {out}");
        assert!(out.contains("\ntrue\nfalse\n"), "stdout: {out}");
        assert!(out.contains("\n3.5\n-0.25\n42\n"), "stdout: {out}");
        assert!(out.contains("MILESTONE_A_OK"), "stdout: {out}");
    } else {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn e2e_generic_enum_payloads_mixed_kinds_nested_and_zero_leaks() {
    let src = r#"
struct Box[T] { value: T }
enum Option[T] { Some(T), None }
enum Result[T, E] { Ok(T), Err(E) }

fun unwrap_or_str(o: Option[string], fallback: string) -> string {
    match o {
        Option[string].Some(s) => {
            return s
        }
        Option[string].None => {
            return fallback
        }
    }
}

fun main() {
    let oi: Option[int] = Option[int].Some(42)
    let os: Option[string] = Option[string].Some("hello payload")
    let on: Option[string] = Option[string].None
    let ri_ok: Result[int, string] = Result[int, string].Ok(99)
    let ri_err: Result[int, string] = Result[int, string].Err("boom")
    let rf_ok: Result[float, string] = Result[float, string].Ok(3.5)
    let nb: Option[Box[string]] = Option[Box[string]].Some(Box[string] { value: "nested" })

    match oi {
        Option[int].Some(v) => say(f"oi={v}")
        Option[int].None => say("oi=none")
    }
    let os_out = unwrap_or_str(os, "nope")
    let on_out = unwrap_or_str(on, "fallback")
    say(f"os={os_out}")
    say(f"on={on_out}")
    match ri_ok {
        Result[int, string].Ok(n) => say(f"ri_ok={n}")
        Result[int, string].Err(e) => say(f"ri_err={e}")
    }
    match ri_err {
        Result[int, string].Ok(n) => say(f"ri_ok={n}")
        Result[int, string].Err(e) => say(f"ri_err={e}")
    }
    match rf_ok {
        Result[float, string].Ok(x) => say(f"rf_ok={x}")
        Result[float, string].Err(e) => say(f"rf_err={e}")
    }
    match nb {
        Option[Box[string]].Some(b) => say(f"nb={b.value}")
        Option[Box[string]].None => say("nb=none")
    }
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("oi=42"), "stdout: {out}");
    assert!(out.contains("os=hello payload"), "stdout: {out}");
    assert!(out.contains("on=fallback"), "stdout: {out}");
    assert!(out.contains("ri_ok=99"), "stdout: {out}");
    assert!(out.contains("ri_err=boom"), "stdout: {out}");
    assert!(out.contains("rf_ok=3.5"), "stdout: {out}");
    assert!(out.contains("nb=nested"), "stdout: {out}");
}

#[test]
fn e2e_cross_module_generic_enums_aliases_collisions_and_local_structs() {
    let dir = std::env::temp_dir().join(format!(
        "krell_xmod_gen_enum_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    fs::write(
        dir.join("mod_a.krl"),
        r#"
pub struct Item {
    label: string
}

pub enum Option[T] {
    Some(T),
    None
}

pub enum Wrapper {
    Held(Item),
    Empty
}

pub fun make_held(label: string) -> Wrapper {
    return Wrapper.Held(Item { label: label })
}

pub fun read_held(w: Wrapper) -> string {
    match w {
        Wrapper.Held(it) => {
            return it.label
        }
        Wrapper.Empty => {
            return "empty"
        }
    }
}

pub fun make_opt_int(v: int) -> Option[int] {
    return Option[int].Some(v)
}

pub fun read_opt_int(o: Option[int]) -> int {
    match o {
        Option[int].Some(v) => {
            return v
        }
        Option[int].None => {
            return -1
        }
    }
}

pub fun make_opt_item(label: string) -> Option[Item] {
    return Option[Item].Some(Item { label: label })
}

pub fun read_opt_item(o: Option[Item]) -> string {
    match o {
        Option[Item].Some(it) => {
            return it.label
        }
        Option[Item].None => {
            return "none"
        }
    }
}
"#,
    )
    .unwrap();

    fs::write(
        dir.join("mod_b.krl"),
        r#"
pub struct Item {
    code: int
}

pub enum Option[T] {
    Some(T),
    None
}

pub fun make_opt_item(code: int) -> Option[Item] {
    return Option[Item].Some(Item { code: code })
}

pub fun read_opt_item(o: Option[Item]) -> int {
    match o {
        Option[Item].Some(it) => {
            return it.code
        }
        Option[Item].None => {
            return -1
        }
    }
}
"#,
    )
    .unwrap();

    let main_krl = dir.join("main.krl");
    fs::write(
        &main_krl,
        r#"
import "mod_a.krl" as a
import "mod_b.krl" as b

fun main() {
    let w = a.make_held("alpha")
    say(f"held={a.read_held(w)}")

    let oi: a.Option[int] = a.Option[int].Some(77)
    say(f"a_oi={a.read_opt_int(oi)}")
    match oi {
        a.Option[int].Some(v) => say(f"match_a={v}")
        a.Option[int].None => say("match_a=none")
    }

    let oa = a.make_opt_item("from-a")
    say(f"oa={a.read_opt_item(oa)}")

    let ob = b.make_opt_item(404)
    say(f"ob={b.read_opt_item(ob)}")

    let bi: b.Option[int] = b.Option[int].Some(9)
    match bi {
        b.Option[int].Some(v) => say(f"match_b={v}")
        b.Option[int].None => say("match_b=none")
    }
}
"#,
    )
    .unwrap();

    let out = Command::new(krell_bin())
        .env("KRELL_CHECK_LEAKS", "1")
        .args(["run", main_krl.to_str().unwrap()])
        .output()
        .expect("run cross-module generic enum test");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "cross-module generic enum failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("held=alpha"), "stdout: {stdout}");
    assert!(stdout.contains("a_oi=77"), "stdout: {stdout}");
    assert!(stdout.contains("match_a=77"), "stdout: {stdout}");
    assert!(stdout.contains("oa=from-a"), "stdout: {stdout}");
    assert!(stdout.contains("ob=404"), "stdout: {stdout}");
    assert!(stdout.contains("match_b=9"), "stdout: {stdout}");
}

#[test]
fn e2e_generic_enum_ownership_while_loops_break_continue_early_return() {
    let src = r#"
struct Box[T] { value: T }
enum Option[T] { Some(T), None }
enum Result[T, E] { Ok(T), Err(E) }

fun early_ret_case(stop_at: int) -> string {
    var i = 0
    var cur: Option[Box[string]] = Option[Box[string]].None
    while i < 20 {
        i = i + 1
        cur = Option[Box[string]].Some(Box[string] { value: f"step-{i}" })
        if i % 2 == 0 {
            match cur {
                Option[Box[string]].Some(b) => {
                    if i == stop_at {
                        return b.value
                    }
                }
                Option[Box[string]].None => {}
            }
            continue
        }
        cur = Option[Box[string]].None
        if i == 15 {
            break
        }
    }
    match cur {
        Option[Box[string]].Some(b) => {
            return b.value
        }
        Option[Box[string]].None => {
            return "stopped-none"
        }
    }
}

fun main() {
    var acc = 0
    var i = 0
    var r: Result[Box[string], string] = Result[Box[string], string].Err("init")
    while i < 100 {
        i = i + 1
        if i % 3 == 0 {
            r = Result[Box[string], string].Err(f"err-{i}")
            match r {
                Result[Box[string], string].Ok(_b) => {
                    acc = acc + 1000
                }
                Result[Box[string], string].Err(_e) => {
                    acc = acc + 1
                }
            }
            continue
        }
        r = Result[Box[string], string].Ok(Box[string] { value: f"ok-{i}" })
        match r {
            Result[Box[string], string].Ok(_b) => {
                acc = acc + 2
            }
            Result[Box[string], string].Err(_e) => {
                acc = acc + 1000
            }
        }
        if i == 50 {
            break
        }
    }
    let er = early_ret_case(8)
    let br = early_ret_case(99)
    say(f"acc={acc} er={er} br={br}")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        out.contains("acc=84 er=step-8 br=stopped-none"),
        "stdout: {out}"
    );
}

#[test]
fn e2e_gc_stats_builtin() {
    let src = r#"
fun main() {
    let _freed = collect_cycles()
    let st = gc_stats()
    let runs = st["runs"] or -1
    let live = st["live"] or -1
    let thr = st["threshold"] or -1
    say(f"runs={runs} live_ok={live >= 0} thr_ok={thr > 0}")
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        out.contains("runs=1 live_ok=true thr_ok=true"),
        "stdout: {out}"
    );
}

#[test]
fn e2e_stdlib_crypto_base64_time_and_cli_flags() {
    let cli_mod = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../stdlib/cli.krl")
        .canonicalize()
        .expect("stdlib/cli.krl");
    let src = format!(
        r#"
import "{}" as cli

fun main() -> ! {{
    let h = sha256("abc")
    let mac = hmac_sha256("key", "The quick brown fox jumps over the lazy dog")
    let enc = base64_encode("foobar")
    let dec = try base64_decode(enc)
    let bad = base64_decode("abc") or "INVALID"
    let ts = format_time_iso(1700000000000)

    let argv = ["serve", "--host", "0.0.0.0", "--port=8080", "--verbose"]
    let flags = cli.parse_flags(argv)
    let host = cli.flag_or(flags, "host", "localhost")
    let port = cli.flag_or(flags, "port", "80")
    let verb = cli.has_flag(argv, "verbose")
    let pos = cli.positional_args(argv)

    say(f"h={{h}}")
    say(f"mac={{mac}}")
    say(f"b64={{enc}}:{{dec}}:{{bad}}")
    say(f"ts={{ts}}")
    say(f"cli={{host}}:{{port}}:{{verb}}:{{pos[0]}}")
}}
"#,
        cli_mod.to_string_lossy().replace('\\', "/")
    );
    let (out, err, code, _) = run_ks(&src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(
        out.contains("h=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        "stdout: {out}"
    );
    assert!(
        out.contains("mac=f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"),
        "stdout: {out}"
    );
    assert!(out.contains("b64=Zm9vYmFy:foobar:INVALID"), "stdout: {out}");
    assert!(out.contains("ts=2023-11-14T22:13:20Z"), "stdout: {out}");
    assert!(out.contains("cli=0.0.0.0:8080:true:serve"), "stdout: {out}");
}

#[test]
fn e2e_interfaces_and_protocols() {
    let src = r#"
interface Describable {
    fun describe(self) -> string
}

struct Dog {
    name: string
}

impl Describable for Dog {
    fun describe(self) -> string {
        return f"dog:{self.name}"
    }
}

enum Light {
    Red
    Green
}

impl Describable for Light {
    fun describe(self) -> string {
        match self {
            Light.Red => return "light:red"
            Light.Green => return "light:green"
        }
    }
}

fun main() {
    let d = Dog { name: "Rex" }
    say(d.describe())
    say(Light.Green.describe())
}
"#;
    let (out, err, code, _) = run_ks(src);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("dog:Rex"), "stdout: {out}");
    assert!(out.contains("light:green"), "stdout: {out}");

    // Missing required method must fail type-checking with clear message.
    let bad = r#"
interface Describable {
    fun describe(self) -> string
}
struct Cat { name: string }
impl Describable for Cat {}
fun main() {}
"#;
    let (_, bad_err, bad_code, _) = run_ks(bad);
    assert_ne!(bad_code, 0);
    assert!(
        bad_err.contains("missing method 'describe'"),
        "stderr: {bad_err}"
    );
}

#[test]
fn e2e_wasm32_hardening_int_map_1024_page_ceiling_and_concat_overflow() {
    let dir = std::env::temp_dir().join(format!(
        "krell_wasm_hard_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mod_krl = dir.join("hard.krl");
    let mod_wasm = dir.join("hard.wasm");
    fs::write(
        &mod_krl,
        r#"
pub fun test_int_map() -> int {
    let m: map[int, int] = { 1: 10, 2: 20 }
    var i = 3
    while i <= 25 {
        m[i] = i * 10
        i = i + 1
    }
    m[2] = 222
    let _rm = remove(m, 5)
    if has(m, 5) {
        return -1
    }
    let v2 = m[2] or -99
    let v25 = m[25] or -99
    let miss = m[999] or 7
    return v2 + v25 + miss + len(m)
}

pub fun test_concat(a: string, b: string) -> string {
    return a + b
}

pub fun test_concat_ptr_pair(a_ptr: int, b_ptr: int) -> string {
    let s1 = "x"
    let s2 = "y"
    return s1 + s2
}

fun main() -> int {
    return 0
}
"#,
    )
    .unwrap();

    let build = Command::new(krell_bin())
        .args([
            "build",
            mod_krl.to_str().unwrap(),
            "--target",
            "wasm32",
            "-o",
            mod_wasm.to_str().unwrap(),
        ])
        .output()
        .expect("build hard.wasm");
    assert!(
        build.status.success(),
        "hard.wasm build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let js_path = dir.join("run_hard.mjs");
    fs::write(
        &js_path,
        format!(
            r#"
import fs from 'node:fs';

const bytes = fs.readFileSync({});
const {{ instance }} = await WebAssembly.instantiate(bytes);
const e = instance.exports;

// 1. Verify standalone wasm32 module has zero imports.
const compiled = await WebAssembly.compile(bytes);
if (WebAssembly.Module.imports(compiled).length !== 0) {{
  throw new Error('standalone wasm32 must have zero imports');
}}

// 2. map[int, int] (insert, resize past 0.70, overwrite, tombstone remove, has, miss, len=24)
const mres = e.test_int_map();
// 222 + 250 + 7 + 24 = 503
if (mres !== 503n) throw new Error('int map got: ' + mres);

// 3. Exact 1,024-page ceiling (64 MiB = 67,108,864 bytes)
const maxBytes = 1024 * 65536;
// First grow close to ceiling (leaving < 64 KiB)
const chunk = 60 * 1024 * 1024;
const p1 = e.__krell_alloc(chunk);
if (p1 <= 0) throw new Error('expected 60 MiB alloc to succeed');
const remaining = maxBytes - e.memory.buffer.byteLength;
// Next alloc grows right up to the exact 1,024-page ceiling.
if (remaining > 0) {{
  const p2 = e.__krell_alloc(remaining);
  if (p2 <= 0) throw new Error('expected fill up to 1024 pages to succeed');
}}
if (e.memory.buffer.byteLength !== maxBytes) {{
  throw new Error('expected exactly 1024 pages, got bytes=' + e.memory.buffer.byteLength);
}}
// Any allocation that needs page 1025 MUST trap cleanly.
let trapped1025 = false;
try {{ e.__krell_alloc(65536); }} catch {{ trapped1025 = true; }}
if (!trapped1025) throw new Error('expected trap past 1024-page ceiling');

// 4. Negative & overflow allocations trap cleanly.
for (const bad of [-1, -100, 0x7ffffff8, 0x7fffffff]) {{
  let trapped = false;
  try {{ e.__krell_alloc(bad); }} catch {{ trapped = true; }}
  if (!trapped) throw new Error('expected alloc trap for ' + bad);
}}

// 5. Explicit la + lb wrap-around guard in __krell_str_concat (0x80000000 + 0x80000000 wraps u32 to 0).
const dv = new DataView(e.memory.buffer);
const pA = 1024;
const pB = 1040;
dv.setUint32(pA, 0x80000000, true);
dv.setUint32(pB, 0x80000000, true);
let trappedWrap = false;
try {{ e.test_concat(BigInt(pA), BigInt(pB)); }} catch {{ trappedWrap = true; }}
if (!trappedWrap) throw new Error('expected concat wrap-around trap');

// Also test la = 0x7ffffffc (exceeds i32::MAX - 4 = 0x7ffffffb)
dv.setUint32(pA, 0x7ffffffc, true);
dv.setUint32(pB, 0, true);
let trappedMax = false;
try {{ e.test_concat(BigInt(pA), BigInt(pB)); }} catch {{ trappedMax = true; }}
if (!trappedMax) throw new Error('expected concat la > i32::MAX-4 trap');

console.log('WASM_HARDENING_OK');
"#,
            serde_json_quote(&mod_wasm.to_string_lossy())
        ),
    )
    .unwrap();

    if let Ok(node) = Command::new("node").arg(&js_path).output() {
        let out = String::from_utf8_lossy(&node.stdout);
        let err = String::from_utf8_lossy(&node.stderr);
        let _ = fs::remove_dir_all(&dir);
        assert!(
            node.status.success(),
            "node WASM hardening failed:\nstdout: {out}\nstderr: {err}"
        );
        assert!(out.contains("WASM_HARDENING_OK"), "stdout: {out}");
    } else {
        let _ = fs::remove_dir_all(&dir);
    }
}

fn serde_json_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}
