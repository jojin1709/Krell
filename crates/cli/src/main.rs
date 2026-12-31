use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand};

mod cache;
mod dap;
mod fmt;
mod lsp;
mod manifest;
mod modules;
mod test_runner;

#[derive(Parser)]
#[command(name = "krell", version)]
#[command(about = "Krell — a friendly little language that compiles to native code.", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create a new Krell project folder with a hello.krl starter file.
    New {
        /// Name of the project folder to create
        name: String,
    },
    /// Check a Krell source file for errors (no output file).
    Check {
        /// Path to a .krl source file (defaults to krell.toml entry)
        file: Option<String>,
        /// Emit machine-readable JSON errors
        #[arg(long)]
        json: bool,
        /// Bypass the incremental per-module check cache
        #[arg(long = "no-cache")]
        no_cache: bool,
    },
    /// Compile a Krell source file to a native executable (or a `.wasm` module with `--target wasm32`).
    Build {
        /// Path to a .krl source file (defaults to krell.toml entry)
        file: Option<String>,
        /// Optional output executable / module path
        #[arg(short = 'o', long = "output")]
        output: Option<String>,
        /// Compilation target: "native" (default) or "wasm32" (pure compute MVP)
        #[arg(long = "target", default_value = "native")]
        target: String,
        /// Enable Cranelift release optimizations (`opt_level = speed`)
        #[arg(short = 'O', long = "release")]
        release: bool,
        /// Native library name to link (repeatable, e.g. --link sqlite3)
        #[arg(long = "link")]
        link: Vec<String>,
        /// Native library search directory (repeatable, e.g. --link-path ./lib)
        #[arg(long = "link-path")]
        link_path: Vec<String>,
    },
    /// Compile and run a Krell source file.
    Run {
        /// Path to a .krl source file (defaults to krell.toml entry)
        file: Option<String>,
        /// Native library name to link (repeatable)
        #[arg(long = "link")]
        link: Vec<String>,
        /// Native library search directory (repeatable)
        #[arg(long = "link-path")]
        link_path: Vec<String>,
    },
    /// Discover and run *_test.krl files with leak checking.
    Test {
        /// File or directory to search for *_test.krl (defaults to ".")
        path: Option<String>,
        /// Emit machine-readable JSON test report
        #[arg(long)]
        json: bool,
        /// Deterministic seed passed via KRELL_TEST_SEED
        #[arg(long)]
        seed: Option<u64>,
        /// Native library name to link (repeatable)
        #[arg(long = "link")]
        link: Vec<String>,
        /// Native library search directory (repeatable)
        #[arg(long = "link-path")]
        link_path: Vec<String>,
    },
    /// Format a Krell source file in place (or verify formatting with --check).
    Fmt {
        /// Path to a .krl source file
        file: String,
        /// Exit with code 1 if the file is not already formatted
        #[arg(long)]
        check: bool,
    },
    /// Run the minimal stdio Language Server Protocol (LSP) server for editors.
    Lsp,
    /// Run the minimal stdio Debug Adapter Protocol (DAP) server for editors.
    Dap,
    /// Add a local path or git dependency to `krell.toml` (and pin git commits in `krell.lock`).
    Add {
        /// Dependency name used in `import "<name>"`
        name: String,
        /// Local filesystem path to the dependency
        #[arg(long)]
        path: Option<String>,
        /// Git repository URL
        #[arg(long)]
        git: Option<String>,
        /// Optional git branch
        #[arg(long)]
        branch: Option<String>,
        /// Optional git tag
        #[arg(long)]
        tag: Option<String>,
        /// Optional git commit revision
        #[arg(long)]
        rev: Option<String>,
    },
    /// Update one or all git dependencies declared in `krell.toml` and refresh `krell.lock`.
    Update {
        /// Optional dependency name to update (defaults to all git dependencies)
        name: Option<String>,
    },
    /// Print the Krell version.
    Version,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::New { name } => cmd_new(&name),
        Commands::Check {
            file,
            json,
            no_cache,
        } => match manifest::resolve_entry(file.as_deref()) {
            Ok(path) => cmd_check(&path, json, no_cache),
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Commands::Build {
            file,
            output,
            target,
            release,
            link,
            link_path,
        } => match manifest::resolve_entry(file.as_deref()) {
            Ok(path) => match target.as_str() {
                "native" => cmd_build(&path, output.as_deref(), release, &link, &link_path)
                    .map(|_| ())
                    .into_exit(),
                "wasm32" => cmd_build_wasm(&path, output.as_deref(), false).into_exit(),
                "wasi" => cmd_build_wasm(&path, output.as_deref(), true).into_exit(),
                other => {
                    eprintln!("unknown target '{other}' (expected 'native', 'wasm32', or 'wasi')");
                    ExitCode::from(1)
                }
            },
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Commands::Run {
            file,
            link,
            link_path,
        } => match manifest::resolve_entry(file.as_deref()) {
            Ok(path) => cmd_run(&path, &link, &link_path),
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Commands::Test {
            path,
            json,
            seed,
            link,
            link_path,
        } => test_runner::cmd_test(path.as_deref(), json, seed, &link, &link_path),
        Commands::Fmt { file, check } => cmd_fmt(&file, check),
        Commands::Lsp => match lsp::run_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("LSP server error: {e}");
                ExitCode::from(1)
            }
        },
        Commands::Dap => match dap::run_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("DAP server error: {e}");
                ExitCode::from(1)
            }
        },
        Commands::Add {
            name,
            path,
            git,
            branch,
            tag,
            rev,
        } => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            manifest::cmd_add(
                &cwd,
                &name,
                path.as_deref(),
                git.as_deref(),
                branch.as_deref(),
                tag.as_deref(),
                rev.as_deref(),
            )
            .into_exit()
        }
        Commands::Update { name } => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            manifest::cmd_update(&cwd, name.as_deref()).into_exit()
        }
        Commands::Version => {
            println!("krell {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
    }
}

trait IntoExit {
    fn into_exit(self) -> ExitCode;
}

impl IntoExit for Result<(), String> {
    fn into_exit(self) -> ExitCode {
        match self {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        }
    }
}

impl IntoExit for ExitCode {
    fn into_exit(self) -> ExitCode {
        self
    }
}

fn cmd_new(name: &str) -> ExitCode {
    let dir = PathBuf::from(name);
    if dir.exists() {
        eprintln!(
            "Oops — '{}' already exists. Pick a different name or remove the existing folder.",
            name
        );
        return ExitCode::from(1);
    }
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("Couldn't create '{}': {}", name, e);
        return ExitCode::from(1);
    }
    let hello = r#"fun add(a: int, b: int) -> int {
    return a + b
}

fun main() {
    let name = "Jojin"
    var total = add(2, 3)
    say("Hello, " + name)
    say(total)
}
"#;
    let file = dir.join("hello.krl");
    if let Err(e) = fs::write(&file, hello) {
        eprintln!("Couldn't write {}: {}", file.display(), e);
        return ExitCode::from(1);
    }
    let toml =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"hello.krl\"\n");
    let manifest_path = dir.join("krell.toml");
    if let Err(e) = fs::write(&manifest_path, toml) {
        eprintln!("Couldn't write {}: {}", manifest_path.display(), e);
        return ExitCode::from(1);
    }
    println!("Created a new Krell project in {}/", name);
    println!("  Try: cd {} && krell run", name);
    ExitCode::SUCCESS
}

#[derive(Clone, Debug)]
struct Diag {
    file: String,
    line: usize,
    col: usize,
    message: String,
    help: String,
}

fn read_source(path: &str) -> Result<String, Diag> {
    fs::read_to_string(path).map_err(|e| Diag {
        file: path.to_string(),
        line: 1,
        col: 1,
        message: format!("could not read file: {e}"),
        help: "Check that the file path is correct and readable.".to_string(),
    })
}

fn check_phase(path: &str, program: &parser::Program) -> Result<(), Diag> {
    types::check(program).map_err(|d| Diag {
        file: path.to_string(),
        line: if d.line == 0 { 1 } else { d.line },
        col: if d.col == 0 { 1 } else { d.col },
        message: d.message,
        help: d.help,
    })
}

fn emit_json(diag: &Diag) {
    // Manual JSON to avoid adding serde.
    let msg = json_escape(&diag.message);
    let help = json_escape(&diag.help);
    let file = json_escape(&diag.file);
    println!(
        "{{\"file\":\"{}\",\"line\":{},\"col\":{},\"message\":\"{}\",\"help\":\"{}\"}}",
        file, diag.line, diag.col, msg, help
    );
}

fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn emit_pretty(diag: &Diag, source: Option<&str>) {
    let use_color = env::var_os("NO_COLOR").is_none();
    let red = if use_color { "\x1b[31m" } else { "" };
    let yellow = if use_color { "\x1b[33m" } else { "" };
    let bold = if use_color { "\x1b[1m" } else { "" };
    let reset = if use_color { "\x1b[0m" } else { "" };
    let cyan = if use_color { "\x1b[36m" } else { "" };

    eprintln!("{bold}{red}Uh oh — Krell tripped over something:{reset}");
    eprintln!(
        "  {cyan}--> {}:{}:{}{reset}",
        diag.file, diag.line, diag.col
    );
    if let Some(src) = source {
        if let Some(line) = src.lines().nth(diag.line.saturating_sub(1)) {
            eprintln!("   |");
            eprintln!("{:>3}| {}", diag.line, line);
            let caret_col = diag.col.saturating_sub(1);
            let spaces = " ".repeat(caret_col);
            eprintln!("   | {spaces}{red}^{reset}");
        }
    }
    eprintln!("   = {bold}What happened:{reset} {}", diag.message);
    eprintln!("   = {yellow}Hint:{reset} {}", diag.help);
}

fn report(diag: &Diag, source: Option<&str>, json: bool) {
    if json {
        emit_json(diag);
    } else {
        emit_pretty(diag, source);
    }
}

const COMPILER_STACK_SIZE: usize = 8 * 1024 * 1024;

fn compile_to_object(path: &str, source: &str, opt_speed: bool) -> Result<Vec<u8>, Diag> {
    let path_owned = path.to_string();
    let source_owned = source.to_string();
    let handle = std::thread::Builder::new()
        .name("krell-compile".to_string())
        .stack_size(COMPILER_STACK_SIZE)
        .spawn(move || compile_to_object_inner(&path_owned, &source_owned, opt_speed))
        .map_err(|e| Diag {
            file: path.to_string(),
            line: 1,
            col: 1,
            message: format!("could not start compiler thread: {e}"),
            help: "Close other heavy programs to free memory and try again.".to_string(),
        })?;
    handle.join().map_err(|_| Diag {
        file: path.to_string(),
        line: 1,
        col: 1,
        message: "compiler thread stopped unexpectedly".to_string(),
        help: "This is a compiler bug. Please report it.".to_string(),
    })?
}

fn compile_to_object_inner(path: &str, source: &str, opt_speed: bool) -> Result<Vec<u8>, Diag> {
    let program = modules::load_program(path, source)?;
    check_phase(path, &program)?;
    let program = types::monomorphize(&program).map_err(|d| Diag {
        file: path.to_string(),
        line: d.line,
        col: d.col,
        message: d.message,
        help: d.help,
    })?;
    let ir_program = ir::lower_with_file(&program, path).map_err(|msg| Diag {
        file: path.to_string(),
        line: 1,
        col: 1,
        message: msg,
        help: "This is a compiler bug in lowering. Please report it.".to_string(),
    })?;
    codegen::generate_with_opt(&ir_program, opt_speed).map_err(|msg| Diag {
        file: path.to_string(),
        line: 1,
        col: 1,
        message: msg,
        help: "This is a compiler bug in code generation. Please report it.".to_string(),
    })
}

fn cmd_check(path: &str, json: bool, no_cache: bool) -> ExitCode {
    let source = match read_source(path) {
        Ok(s) => s,
        Err(d) => {
            report(&d, None, json);
            return ExitCode::from(1);
        }
    };
    let entry_path = Path::new(path);
    let cache_dir = cache::cache_dir_for(entry_path);
    let cache_key = if no_cache {
        None
    } else {
        let mut visiting = std::collections::HashSet::new();
        let overrides = std::collections::HashMap::new();
        cache::compute_module_key(entry_path, &source, &overrides, &mut visiting)
    };
    if let Some(ref key) = cache_key {
        if let Some(cached) = cache::load_entry(&cache_dir, key) {
            return match cached {
                Ok(()) => {
                    if json {
                        println!(
                            "{{\"ok\":true,\"file\":\"{}\",\"cached\":true}}",
                            json_escape(path)
                        );
                    } else {
                        println!("All clear! {} looks good (cached).", path);
                    }
                    ExitCode::SUCCESS
                }
                Err(d) => {
                    report(&d, Some(&source), json);
                    ExitCode::from(1)
                }
            };
        }
    }
    let result =
        modules::load_program(path, &source).and_then(|program| check_phase(path, &program));
    if let Some(ref key) = cache_key {
        cache::save_entry(&cache_dir, key, &result);
    }
    match result {
        Ok(()) => {
            if json {
                println!(
                    "{{\"ok\":true,\"file\":\"{}\",\"cached\":false}}",
                    json_escape(path)
                );
            } else {
                println!("All clear! {} looks good.", path);
            }
            ExitCode::SUCCESS
        }
        Err(d) => {
            report(&d, Some(&source), json);
            ExitCode::from(1)
        }
    }
}

fn cmd_build_wasm(path: &str, output: Option<&str>, enable_wasi: bool) -> Result<(), String> {
    let source = match read_source(path) {
        Ok(s) => s,
        Err(d) => {
            report(&d, None, false);
            return Err("build failed".to_string());
        }
    };
    let program = match modules::load_program(path, &source) {
        Ok(p) => p,
        Err(d) => {
            report(&d, Some(&source), false);
            return Err("build failed".to_string());
        }
    };
    if let Err(d) = check_phase(path, &program) {
        report(&d, Some(&source), false);
        return Err("build failed".to_string());
    }
    let program = types::monomorphize(&program).map_err(|d| {
        report(
            &Diag {
                file: path.to_string(),
                line: d.line,
                col: d.col,
                message: d.message,
                help: d.help,
            },
            Some(&source),
            false,
        );
        "build failed".to_string()
    })?;
    let ir_program = ir::lower_with_file(&program, path)
        .map_err(|msg| format!("IR lowering failed for '{path}': {msg}"))?;
    let wasm_bytes = if enable_wasi {
        codegen::generate_wasi(&ir_program)
    } else {
        codegen::generate_wasm32(&ir_program)
    }
    .map_err(|msg| format!("wasm32 build error in '{path}': {msg}"))?;
    let out_path = match output {
        Some(o) => PathBuf::from(o),
        None => Path::new(path).with_extension("wasm"),
    };
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create '{}': {e}", parent.display()))?;
    }
    fs::write(&out_path, &wasm_bytes)
        .map_err(|e| format!("could not write '{}': {e}", out_path.display()))?;
    println!(
        "Built {} ({} bytes, {})",
        out_path.display(),
        wasm_bytes.len(),
        if enable_wasi { "wasi" } else { "wasm32" }
    );
    Ok(())
}

fn find_runtime_lib() -> Result<PathBuf, String> {
    // Look relative to the executable, then in target/debug and target/release.
    let exe = env::current_exe().map_err(|e| format!("could not locate krell exe: {e}"))?;
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));

    let candidates = [
        exe_dir.join("krell_runtime.lib"),
        exe_dir.join("libkrell_runtime.a"),
        PathBuf::from("target/debug/krell_runtime.lib"),
        PathBuf::from("target/release/krell_runtime.lib"),
        PathBuf::from("target/debug/libkrell_runtime.a"),
        PathBuf::from("target/release/libkrell_runtime.a"),
    ];
    for c in &candidates {
        if c.exists() {
            return Ok(c.clone());
        }
    }

    // Try cargo metadata-based target dir.
    if let Ok(output) = Command::new("cargo")
        .args(["metadata", "--format-version=1", "--no-deps"])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // very small manual parse: look for "target_directory":"..."
            if let Some(idx) = stdout.find("\"target_directory\":\"") {
                let rest = &stdout[idx + "\"target_directory\":\"".len()..];
                if let Some(end) = rest.find('"') {
                    let target_dir = rest[..end].replace("\\\\", "\\");
                    for profile in ["debug", "release"] {
                        let p = PathBuf::from(&target_dir)
                            .join(profile)
                            .join("krell_runtime.lib");
                        if p.exists() {
                            return Ok(p);
                        }
                        let p2 = PathBuf::from(&target_dir)
                            .join(profile)
                            .join("libkrell_runtime.a");
                        if p2.exists() {
                            return Ok(p2);
                        }
                    }
                }
            }
        }
    }

    Err("could not find the Krell runtime library (krell_runtime.lib). Try building the project with `cargo build -p runtime` first.".to_string())
}

#[cfg(any(debug_assertions, not(windows)))]
fn ensure_runtime_built() -> Result<PathBuf, String> {
    if let Ok(p) = find_runtime_lib() {
        return Ok(p);
    }
    // Try to build it.
    let status = Command::new("cargo")
        .args(["build", "-p", "krell-runtime"])
        .status()
        .map_err(|e| format!("failed to run cargo to build runtime: {e}"))?;
    if !status.success() {
        return Err("failed to build the Krell runtime (cargo build -p runtime).".to_string());
    }
    find_runtime_lib()
}

#[cfg(any(debug_assertions, not(windows), test))]
fn linker_extra_args(is_gnu: bool) -> &'static [&'static str] {
    if is_gnu {
        &[
            "link-arg=-lmingwex",
            "link-arg=-lmsvcrt",
            "link-arg=-lmingwex",
            "link-arg=-lkernel32",
        ]
    } else {
        // On windows-msvc, rustc automatically links the MSVC CRT.
        &[]
    }
}

fn bundled_layout() -> Option<(PathBuf, PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?;
    let lld = root.join("tools").join("lld-link.exe");
    let dll = root.join("lib").join("krell_runtime.dll");
    let imp = root.join("lib").join("krell_runtime.dll.lib");
    if lld.exists() && dll.exists() && imp.exists() {
        Some((lld, dll, imp))
    } else {
        None
    }
}

fn link_with_lld(
    lld: &Path,
    dll: &Path,
    imp: &Path,
    obj_path: &Path,
    exe_path: &Path,
    link_libs: &[String],
    link_paths: &[PathBuf],
) -> Result<PathBuf, String> {
    let mut cmd = Command::new(lld);
    cmd.arg("/nologo")
        .arg("/subsystem:console")
        .arg("/entry:krell_main_crt")
        .arg(format!("/out:{}", exe_path.display()))
        .arg(obj_path)
        .arg(imp);
    for dir in link_paths {
        cmd.arg(format!("/LIBPATH:{}", dir.display()));
    }
    for lib in link_libs {
        if lib.ends_with(".lib") || lib.ends_with(".dll.lib") {
            cmd.arg(lib);
        } else {
            cmd.arg(format!("{lib}.lib"));
        }
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to run bundled lld-link ({}): {e}", lld.display()))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{stdout}{stderr}");
        if combined.contains("LNK1181") || combined.contains("cannot open input file") {
            return Err(format!(
                "missing linked library while linking (lld-link):\n{combined}\nHint: Check `--link <lib>` / `--link-path <dir>` or `[link]` in krell.toml."
            ));
        }
        return Err(format!("linking failed (lld-link):\n{combined}"));
    }

    let out_dir = exe_path.parent().unwrap_or_else(|| Path::new("."));
    let dest_dll = out_dir.join("krell_runtime.dll");
    if dest_dll != dll {
        fs::copy(dll, &dest_dll).map_err(|e| {
            format!(
                "linked executable, but failed to copy krell_runtime.dll to {}: {e}",
                dest_dll.display()
            )
        })?;
    }
    Ok(dest_dll)
}

fn link_exe(
    obj_path: &Path,
    exe_path: &Path,
    link_libs: &[String],
    link_paths: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    if let Some((lld, dll, imp)) = bundled_layout() {
        let copied = link_with_lld(&lld, &dll, &imp, obj_path, exe_path, link_libs, link_paths)?;
        return Ok(Some(copied));
    }

    #[cfg(all(not(debug_assertions), windows))]
    {
        let root = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.display().to_string()))
            .unwrap_or_else(|| "<krell dir>".to_string());
        return Err(format!(
            "bundled toolchain missing under {root}: expected tools\\lld-link.exe, lib\\krell_runtime.dll, and lib\\krell_runtime.dll.lib (release builds do not fall back to rustc)"
        ));
    }

    #[cfg(any(debug_assertions, not(windows)))]
    {
        let bundled_unix = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("lib").join("libkrell_runtime.a")))
            .filter(|p| p.exists());
        let runtime = match bundled_unix {
            Some(p) => p,
            None => ensure_runtime_built()?,
        };
        link_with_rustc_dev(obj_path, exe_path, &runtime, link_libs, link_paths)?;
        Ok(None)
    }
}

#[cfg(any(debug_assertions, not(windows)))]
fn link_with_rustc_dev(
    obj_path: &Path,
    exe_path: &Path,
    runtime: &Path,
    link_libs: &[String],
    link_paths: &[PathBuf],
) -> Result<(), String> {
    let _runtime_dir = runtime
        .parent()
        .ok_or_else(|| "runtime library path has no parent".to_string())?;

    // Write shim.
    let shim_dir = exe_path
        .parent()
        .ok_or_else(|| "output path has no parent".to_string())?;
    let stem = exe_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out");
    let shim_path = shim_dir.join(format!("__krell_shim_{stem}.rs"));
    let shim = r#"extern "C" {
    fn krell_entry();
    fn krell_rt_run_entry(entry: unsafe extern "C" fn());
}
fn main() {
    unsafe {
        krell_rt_run_entry(krell_entry);
    }
}
"#;
    fs::write(&shim_path, shim).map_err(|e| format!("could not write shim: {e}"))?;

    let mut cmd = Command::new("rustc");
    cmd.arg(&shim_path)
        .arg("-O")
        .arg("-o")
        .arg(exe_path)
        .arg("-C")
        .arg(format!("link-arg={}", obj_path.display()))
        .arg("-C")
        .arg(format!("link-arg={}", runtime.display()));
    for extra in linker_extra_args(cfg!(all(windows, target_env = "gnu"))) {
        cmd.arg("-C").arg(extra);
    }
    if cfg!(target_os = "linux") {
        cmd.arg("-C").arg("link-arg=-lssl");
        cmd.arg("-C").arg("link-arg=-lcrypto");
    }
    for dir in link_paths {
        if cfg!(all(windows, target_env = "msvc")) {
            cmd.arg("-C")
                .arg(format!("link-arg=/LIBPATH:{}", dir.display()));
        } else {
            cmd.arg("-C").arg(format!("link-arg=-L{}", dir.display()));
        }
    }
    for lib in link_libs {
        if cfg!(all(windows, target_env = "msvc")) && !lib.ends_with(".lib") {
            cmd.arg("-C").arg(format!("link-arg={lib}.lib"));
        } else {
            cmd.arg("-C").arg(format!("link-arg=-l{lib}"));
        }
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to run rustc linker: {e}"))?;
    let _ = fs::remove_file(&shim_path);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet = stderr.lines().take(20).collect::<Vec<_>>().join("\n");
        if stderr.contains("cannot find -l")
            || stderr.contains("unable to find library")
            || stderr.contains("library not found")
            || (stderr.contains("library '") && stderr.contains("not found"))
            || stderr.contains("LNK1181")
        {
            return Err(format!(
                "missing linked library while linking (rustc):\n{snippet}\nHint: Check `--link <lib>` / `--link-path <dir>` or `[link]` in krell.toml."
            ));
        }
        return Err(format!("linking failed (rustc):\n{snippet}"));
    }
    Ok(())
}

fn build_exe(
    path: &str,
    source: &str,
    output: Option<&Path>,
    opt_speed: bool,
    cli_libs: &[String],
    cli_paths: &[String],
) -> Result<(PathBuf, Option<PathBuf>), Diag> {
    let src_path = PathBuf::from(path);
    let obj_cache_dir = cache::obj_cache_dir_for(&src_path);
    let obj_key = {
        let mut visiting = std::collections::HashSet::new();
        let overrides = std::collections::HashMap::new();
        cache::compute_module_key(&src_path, source, &overrides, &mut visiting).map(|k| {
            let mode: &[u8] = if opt_speed { b"opt" } else { b"dev" };
            cache::hash_bytes_hex(&[k.as_bytes(), mode])
        })
    };
    let obj_bytes = if let Some(ref k) = obj_key {
        if let Some(hit) = cache::load_obj(&obj_cache_dir, k) {
            hit
        } else {
            let built = compile_to_object(path, source, opt_speed)?;
            cache::save_obj(&obj_cache_dir, k, &built);
            built
        }
    } else {
        compile_to_object(path, source, opt_speed)?
    };
    let (mut link_libs, mut link_paths) = manifest::load_link_config(&src_path);
    for l in cli_libs {
        if !link_libs.contains(l) {
            link_libs.push(l.clone());
        }
    }
    for p in cli_paths {
        link_paths.push(PathBuf::from(p));
    }
    let stem = src_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("program");
    let out_dir = src_path.parent().unwrap_or_else(|| Path::new("."));
    let exe_path = match output {
        Some(p) => {
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            p.to_path_buf()
        }
        None => {
            if cfg!(windows) {
                out_dir.join(format!("{}.exe", stem))
            } else {
                out_dir.join(stem)
            }
        }
    };
    let obj_path = exe_path.with_extension(if cfg!(windows) { "obj" } else { "o" });

    fs::write(&obj_path, &obj_bytes).map_err(|e| Diag {
        file: path.to_string(),
        line: 1,
        col: 1,
        message: format!("could not write object file: {e}"),
        help: "Check that the output directory is writable.".to_string(),
    })?;

    let copied_dll = link_exe(&obj_path, &exe_path, &link_libs, &link_paths).map_err(|msg| Diag {
        file: path.to_string(),
        line: 1,
        col: 1,
        message: msg,
        help: "Make sure the bundled tools\\lld-link.exe and lib\\krell_runtime.* files are present next to krell.exe.".to_string(),
    })?;

    // Clean up object file.
    let _ = fs::remove_file(&obj_path);

    Ok((exe_path, copied_dll))
}

fn cmd_build(
    path: &str,
    output: Option<&str>,
    opt_speed: bool,
    link_libs: &[String],
    link_paths: &[String],
) -> Result<PathBuf, String> {
    let source = read_source(path).map_err(|d| {
        emit_pretty(&d, None);
        "build failed".to_string()
    })?;
    let (exe, copied_dll) = build_exe(
        path,
        &source,
        output.map(Path::new),
        opt_speed,
        link_libs,
        link_paths,
    )
    .map_err(|d| {
        emit_pretty(&d, Some(&source));
        "build failed".to_string()
    })?;
    println!("Built {} — nice!", exe.display());
    if let Some(dll) = copied_dll {
        println!("Copied krell_runtime.dll to {}", dll.display());
    }
    Ok(exe)
}

fn cmd_fmt(path: &str, check: bool) -> ExitCode {
    let source = match read_source(path) {
        Ok(s) => s,
        Err(d) => {
            emit_pretty(&d, None);
            return ExitCode::from(1);
        }
    };
    let formatted = fmt::format_source(&source);
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    if check {
        if normalized == formatted {
            println!("{path} is already nicely formatted!");
            ExitCode::SUCCESS
        } else {
            eprintln!("{path} needs formatting. Run `krell fmt {path}` to fix it.");
            ExitCode::from(1)
        }
    } else if normalized == formatted {
        println!("{path} is already nicely formatted!");
        ExitCode::SUCCESS
    } else {
        match fs::write(path, formatted) {
            Ok(()) => {
                println!("Formatted {path} — squeaky clean!");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Could not write {path}: {e}");
                ExitCode::from(1)
            }
        }
    }
}

fn cmd_run(path: &str, link_libs: &[String], link_paths: &[String]) -> ExitCode {
    let source = match read_source(path) {
        Ok(s) => s,
        Err(d) => {
            emit_pretty(&d, None);
            return ExitCode::from(1);
        }
    };
    let (exe, _copied_dll) = match build_exe(path, &source, None, false, link_libs, link_paths) {
        Ok(p) => p,
        Err(d) => {
            emit_pretty(&d, Some(&source));
            return ExitCode::from(1);
        }
    };

    let exe_to_run = if exe.components().count() == 1 {
        Path::new(".").join(&exe)
    } else {
        exe.clone()
    };
    let status = match Command::new(&exe_to_run).status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Couldn't run {}: {e}", exe.display());
            return ExitCode::from(1);
        }
    };

    if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(status.code().unwrap_or(1) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::linker_extra_args;

    #[test]
    fn linker_flags_match_target_env() {
        assert_eq!(
            linker_extra_args(true),
            &[
                "link-arg=-lmingwex",
                "link-arg=-lmsvcrt",
                "link-arg=-lmingwex",
                "link-arg=-lkernel32",
            ]
        );
        assert!(linker_extra_args(false).is_empty());
    }
}
