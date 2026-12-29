<p align="center">
  <img src="docs/assets/emblem.svg" width="108" height="108" alt="Kestrel Logo" />
</p>

<h1 align="center">Kestrel</h1>

<p align="center"><em>A beginner-friendly, fast, memory-safe programming language that compiles to native code.</em></p>

<p align="center"><em>Written in pure Rust with a Cranelift backend — no VM, no garbage collector, no semicolons.</em></p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust-orange?style=flat-square&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/Backend-Cranelift-30363d?style=flat-square" alt="Cranelift">
  <img src="https://img.shields.io/badge/Platform-Windows%20x86__64-0078D6?style=flat-square&logo=windows&logoColor=white" alt="Windows x86_64">
  <img src="https://img.shields.io/badge/Status-v0.4.0%20Pre--release-238636?style=flat-square" alt="Status">
  <a href="https://github.com/jojin1709/kestrel/actions/workflows/ci.yml"><img src="https://github.com/jojin1709/kestrel/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-30363d?style=flat-square" alt="License"></a>
  <br>
  <a href="https://github.com/jojin1709/kestrel"><img src="https://img.shields.io/github/stars/jojin1709/kestrel?style=social" alt="GitHub stars"></a>
  <a href="https://github.com/sponsors/jojin1709"><img src="https://img.shields.io/github/sponsors/jojin1709?style=social&label=Sponsor" alt="GitHub Sponsors"></a>
</p>

<p align="center">Pure Rust + Cranelift · Native executables · Structs, arrays &amp; maps · Explicit errors · Modules · File I/O &amp; JSON · Resource Contracts · No GC</p>

<p align="center">
  <a href="spec/grammar.md">Language Spec</a> ·
  <a href="INSTALL.md">Install Guide</a> ·
  <a href="docs/PLAN.md">Build Plan</a> ·
  <a href="docs/DESIGN.md">Design Notes</a> ·
  <a href="examples/hello.ks">Hello</a> ·
  <a href="examples/structs.ks">Structs</a> ·
  <a href="examples/arrays.ks">Arrays</a> ·
  <a href="examples/maps.ks">Maps</a> ·
  <a href="examples/modules/main.ks">Modules</a> ·
  <a href="examples/todo/main.ks">Todo App</a> ·
  <a href="examples/config.ks">JSON Config</a> ·
  <a href="https://github.com/jojin1709/kestrel/issues">Issues</a>
</p>

<p align="center">Made in India 🇮🇳 by <a href="https://github.com/jojin1709">JOJIN JOHN</a> · <a href="https://github.com/sponsors/jojin1709">❤️ Sponsor me</a> · <a href="https://www.linkedin.com/in/jojin-john/">LinkedIn</a></p>

---

## Why Kestrel

- **Clean, Readable Syntax** — Small keyword surface, type inference for `let`/`var`, no semicolons, `struct`, `map`, `import`, `for-in`, `if`/`else if`/`else`, `while`, `break`, `continue`, short-circuiting `&&`/`||`, and `str()`.
- **Explicit Error Handling (No Hidden Exceptions)** — Fallible functions (`-> T !` / `-> !`) use a hidden `err_out` pointer with **zero heap allocation on the success path**. Callers handle errors with `try`, short-circuiting `or`, or `catch err { ... }` (void `-> !` calls may fall through after `catch`). `main() -> !` prints the error and exits `1`.
- **Native Speed via Cranelift** — Compiles straight to native `x86_64` COFF object code and links with bundled `lld-link.exe` against `kestrel_runtime.dll` (no interpreter, VM, or external C toolchain required in release builds).
- **No Garbage Collector** — `int`, `float`, and `bool` are native Cranelift values (`i64`/`f64`/`i64`). Heap values (`string`, `struct`, `[T]`, `map[K, V]`, `json`) live in a thread-safe reference-counted slab `Store` (`OnceLock<Mutex<Store>>`) with **iterative** release (verified at 100,000+ depth) and on-demand `collect_cycles()`.
- **Checked Runtime Errors & Stack Traces** — Array out-of-bounds, `pop()` on empty array, `remove_at()` out-of-bounds, `substr()` out-of-range, integer/float divide by zero, integer modulo by zero, `i64::MIN / -1`, and excessive recursion (`MAX_CALL_DEPTH = 100,000` on a 128 MB user stack) print a friendly message with file, line, and zero-allocation runtime stack trace, and exit with code `1`.
- **Friendly Compile Diagnostics** — Invalid syntax and type errors report file, line, column, caret, plain-English explanation, and a suggested fix, with `MAX_DEPTH = 128` on an 8 MB parser thread. Supports `NO_COLOR` and `--json` for tooling.
- **Milestone 4 Standard Builtins** — Unicode-aware string functions (`len`, `substr`, `trim`, `to_upper`, `to_lower`, `contains`, `starts_with`, `ends_with`, `replace`, fallible `split`, `parse_int`, `parse_float`), math & conversions (`abs`, `min`, `max`, `floor`, `ceil`, `round`, `pow`, `sqrt`, `to_float`, fallible `to_int`), file I/O (`read_file`, `write_file`, `append_file`, `file_exists`), keyboard `input()`, and `serde_json` JSON (`json` type).
- **Safety Limits (`@limit` & `@allow`) — not a secure sandbox** — `@limit(memory: 64MB, steps: 1_000_000)` enforces live heap-byte and call/loop step budgets **per thread tree** (spawned threads share the parent's remaining `Arc<Mutex<ContractFrame>>` budget; zero extra loop instructions when unused; tighten-only nesting). `@allow(fs.read: "data/", fs.write: false, net: false)` enforces tighten-only, thread-inherited file and network permissions with path normalization and UNC/device rejection. These are guardrails against accidental bugs, not a secure sandbox against untrusted code.
- **Networking, Threads & Tooling (v0.4.0)** — `spawn(worker)` / `join(t)` multi-threading, HTTPS/TLS via Windows SChannel (`native-tls` on MSVC/release builds), `kestrel fmt [--check]`, and minimal stdio `kestrel lsp`.
- **Simple, Modular Workspace** — Seven focused Rust crates (`lexer` → `parser` → `types` → `ir` → `codegen` → `runtime` → `cli`).

---

## Examples

### Hello (`examples/hello.ks`)

```kestrel
fun add(a: int, b: int) -> int {
    return a + b
}

fun main() {
    let name = "Jojin"
    var total = add(2, 3)
    say("Hello, " + name)
    say(total)
}
```

### Files & JSON

```kestrel
fun main() -> ! {
    let cfg = json_object()
    try json_set(cfg, "host", json_from_str("localhost"))
    try json_set(cfg, "port", json_from_int(8080))
    try json_set(cfg, "greeting", json_from_str("നമസ്കാരം"))

    try write_file("config.json", json_stringify(cfg))
    let parsed = try json_parse(try read_file("config.json"))
    let host = try json_as_string(try json_get(parsed, "host"))
    let port = try json_as_int(try json_get(parsed, "port"))
    say(host + ":" + str(port))
}
```

More examples: [`examples/structs.ks`](examples/structs.ks), [`examples/arrays.ks`](examples/arrays.ks), [`examples/maps.ks`](examples/maps.ks), [`examples/modules/main.ks`](examples/modules/main.ks), [`examples/todo/main.ks`](examples/todo/main.ks), and [`examples/config.ks`](examples/config.ks).

### Resource Contracts & Permissions (Milestone 5)

```kestrel
@limit(memory: 16MB, steps: 100_000)
@allow(fs.read: "data/", fs.write: false, net: false)
fun load_report(name: string) -> string ! {
    return try read_file("data/" + name)
}

fun main() {
    let text = load_report("summary.txt") or "blocked or missing"
    say(text)
}
```

Nested `@limit` and `@allow` scopes are **tighten-only** (inner functions cannot raise an outer budget or grant denied file access). Programs without `@limit` pay zero loop-check overhead; unannotated functions outside `@allow` remain unrestricted.

### Key rules

- `let` vs `var`: `let` prevents **reassigning the variable name** (`x = ...`). Struct, array, and map **contents** are mutable through both `let` and `var` bindings, including function parameters.
- **Shared references**: assigning `let b = a` shares the same array, struct, or map (refcounted, not deep-copied). `json_set` and `json_push` **deep-copy** JSON values so JSON cannot form reference cycles.
- **`for-in` snapshot**: `for x in xs { ... }` (and `for k in m { ... }`) snapshots the handle and initial length/keys once.
- **Unicode strings**: `len(s)` and `substr(s, start, count)` count Unicode scalar values (`chars()`). `split(s, "")` returns an explicit error.
- **Math note**: `sqrt(x)` returns `NaN` for negative inputs (IEEE 754). `to_int(x)` is fallible and errors on `NaN`, `±Infinity`, or out-of-range values.
- **`say()`**: prints primitives, strings, arrays, structs, maps, and JSON using an iterative, cycle-safe formatter (`<cycle>`).

---

## Quick Start

### Use Kestrel (no Rust, MinGW, or Visual Studio needed)

Download **`kestrel-windows-x86_64.zip`** (and optional `.sha256` checksum) from the **[`v0.4.0` pre-release](https://github.com/jojin1709/kestrel/releases/tag/v0.4.0)** and unzip it — nothing else to install:

```powershell
.\kestrel.exe --version
.\kestrel.exe run examples\hello.ks
.\kestrel.exe build examples\hello.ks -o my_app.exe
.\my_app.exe
```

> **Note on distributing built apps:** `kestrel build` automatically copies `kestrel_runtime.dll` next to your output `.exe`. Keep `kestrel_runtime.dll` in the same folder when sharing the executable. See [INSTALL.md](INSTALL.md) for full details.

### Build from source (requires Rust)

> **Requirements:** Rust toolchain (`cargo` / `rustc`). On Windows, either `x86_64-pc-windows-msvc` (with VS Build Tools) or `x86_64-pc-windows-gnu` works. Dev/debug builds use `rustc` as the linker fallback when bundled `tools\lld-link.exe` is not present; release builds never fall back to `rustc`.

```powershell
# Run the full test suite (all 7 crates + E2E tests)
cargo test --all

# Check a file (pretty diagnostics, or pass --json)
cargo run -p cli -- check examples/structs.ks
cargo run -p cli -- check --json examples/arrays.ks

# Compile and run examples as native executables
cargo run -p cli -- run examples/hello.ks
cargo run -p cli -- run examples/structs.ks
cargo run -p cli -- run examples/arrays.ks
cargo run -p cli -- run examples/maps.ks
cargo run -p cli -- run examples/modules/main.ks
cargo run -p cli -- run examples/todo/main.ks
cargo run -p cli -- run examples/config.ks
```

### CLI Commands

| Command | Description |
| --- | --- |
| `kestrel new <name>` | Create a new project folder with a starter `hello.ks` file. |
| `kestrel check [--json] <file>` | Lex, parse, load imports, and type-check a file without emitting an executable. |
| `kestrel build [-o <path>] <file>` | Compile to native object code, link `<name>.exe` (or `<path>`), and copy `kestrel_runtime.dll` next to it (when using the bundled toolchain). |
| `kestrel run <file>` | Build and execute the resulting native executable (`KESTREL_CHECK_LEAKS=1` checks zero live heap objects; `KESTREL_REPORT_PEAK_MEM=1` prints peak working set MB). |
| `kestrel fmt [--check] <file>` | Format a `.ks` source file in place (4-space indent, LF newlines, idempotent) or check formatting in CI. |
| `kestrel lsp` | Run the minimal stdio Language Server Protocol server. |
| `kestrel version` / `--version` | Print the Kestrel version (`kestrel 0.4.0`). |

### VS Code Extension

Download **`kestrel-lang-0.4.0.vsix`** from the **[`v0.4.0` pre-release](https://github.com/jojin1709/kestrel/releases/tag/v0.4.0)** (or use [`editors/vscode/kestrel-lang-0.4.0.vsix`](editors/vscode)) for syntax highlighting, snippets, live `kestrel lsp` errors, **Kestrel: Run File**, and **Kestrel: Format File**:

```powershell
code --install-extension kestrel-lang-0.4.0.vsix
```

Or in VS Code: **Extensions** → `...` → **Install from VSIX...**. Set `kestrel.path` in Settings if `kestrel.exe` is not on your `PATH`. See [`editors/vscode/README.md`](editors/vscode/README.md).

---

## Known Limitations

- **Recursion depth limit**: User programs run on a dedicated 128 MB stack thread. Calls nested deeper than `100,000` frames (`MAX_CALL_DEPTH = 100,000`) exit cleanly with code `1` and a friendly runtime error message instead of overflowing the OS stack.
- **Reference cycles**: Acyclic data is freed immediately when refcounts reach zero; deliberate reference cycles stay live until `collect_cycles()` is called or process exit. `say()` detects cycles safely and prints `<cycle>`. (JSON values are deep-copied, so they cannot form cycles.)
- **Direct struct self-containment**: `struct A { next: A }` (or mutual direct cycles `A -> B -> A`) is a compile error. Use array indirection (`[Node]`).
- **`@allow` / `@limit` are safety limits, not a secure sandbox**: They guard against runaway budgets and accidental file/network access within a thread tree, but do not provide OS-level isolation (for example, filesystem checks have a check-then-open TOCTOU race). See [`docs/SECURITY_REVIEW.md`](docs/SECURITY_REVIEW.md).
- **`sqrt()` on negatives**: Returns `NaN` (standard IEEE 754 behavior).
- **Platform & TLS**: currently targets Windows `x86_64` with multi-threaded `OnceLock<Mutex<Store>>`. HTTPS/TLS uses Windows SChannel (`native-tls`) on MSVC/release builds; `windows-gnu` source builds fall back to plain `http://`.

---

## Milestones

| Milestone | Scope | Status |
| --- | --- | --- |
| **Milestone 1** | Pipeline + `hello.ks`: `int`, `float`, `bool`, `string`, `let`/`var`, block scoping, `if`/`else`, `while`, functions, `say()`, refcounted strings, CLI, E2E tests. | **Done** |
| **Milestone 2** | Structs & arrays: struct defs/literals/field access, array literals/indexing/`len`/`push`, `for-in` loops (snapshotted), `else if`, `break`/`continue`, iterative refcount release, cycle-safe `say()`, checked out-of-bounds & divide-by-zero runtime errors, `thread_local!` slab store, zero-leak E2E checks. | **Done** |
| **Milestone 3** | Explicit error handling (`T !`, `!`, `fail`, `try`, short-circuit `or`, `catch`, zero-alloc `err_out` ABI, `main() -> !`), insertion-ordered maps (`map[K, V]`, `has`/`remove`/`keys`/`len`, fallible `m[k]`), and relative modules/imports (`as` alias, diamond cache, circular import detection). | **Done** |
| **Milestone 4** | Unicode string builtins (`len`, `substr`, `trim`, `split`, `replace`, `parse_int`/`parse_float`), math (`abs`/`min`/`max`/`floor`/`ceil`/`round`/`pow`, `sqrt` returning `NaN` for negatives, `to_float`, fallible `to_int`), file I/O (`read_file`/`write_file`/`append_file`/`file_exists`), keyboard `input()`, and `serde_json` JSON (deep-copy, bounded depth `128`). | **Done** |
| **Milestone 5** | Resource Contracts (`@limit(memory: ..., steps: ...)`) with tracked live heap bytes, call/loop step budgets, zero loop overhead when unused, and tighten-only nesting; plus `@allow(fs.read: ..., fs.write: ..., net: ...)` with normalized `..` path-traversal rejection. | **Done** |
| **Milestone 6** | Module visibility (`pub fun` / `pub struct`, backwards-compatible) and iterative `collect_cycles() -> int` root-counting + mark-sweep cycle collector. | **Done** |
| **Milestone 7** | OS/CLI/directory stdlib (`args`, `env`, `time_ms`, `sleep`, `list_dir`, `make_dir`, `delete_file`) and dependency-free HTTP/1.1 (`http_get`, `http_post`, `http://` only) actively enforcing `@allow(net: ...)`. | **Done** |
| **Milestone 8** | Developer tooling: `kestrel fmt [--check] <file>`, minimal stdio `kestrel lsp`, runtime stack traces, HTTPS/TLS (`native-tls`), multi-threading (`spawn`/`join`), and per-thread-tree `@limit`/`@allow` safety limits. | **Done** |

---

## Architecture

```mermaid
flowchart LR
    SRC[".ks Source"] --> LEX["lexer (logos)"]
    LEX --> PAR["parser (AST + Spans)"]
    PAR --> TYP["types (Checker)"]
    TYP --> IR["ir (Stack IR)"]
    IR --> CG["codegen (Cranelift)"]
    CG --> LLD["lld-link.exe"]
    RT["kestrel_runtime.dll"] --> LLD
    LLD --> EXE["Native .exe (+ DLL)"]
    CLI["cli (clap)"] -. "orchestrates" .-> LEX
```

| Crate | Responsibility |
| --- | --- |
| [`crates/lexer`](crates/lexer) | `logos`-based tokenizer with `line`/`col` positions, comments, and string escapes. |
| [`crates/parser`](crates/parser) | Recursive-descent + Pratt expression parser on an 8 MB stack thread producing a spanned AST (`MAX_DEPTH = 128`, iterative `else if`). |
| [`crates/types`](crates/types) | Type checker with lexical block scoping, struct cycle detection, fallible error checking, maps, JSON, builtins, and spanned diagnostics. |
| [`crates/ir`](crates/ir) | Linear stack-machine IR with struct/array/map/JSON/error/I/O/math/string ops, `for-in` snapshot, block/loop-exit cleanup, and source lines (no string constant folding). |
| [`crates/codegen`](crates/codegen) | Cranelift (`cranelift-object`) lowering to Windows `x86_64` COFF object with SSA block-param stack preservation, hidden `err_out` ABI, checked div/mod/overflow, and exported `kestrel_main_crt` entry. |
| [`crates/runtime`](crates/runtime) | Rust `staticlib` + `cdylib` (`kestrel_runtime.dll`) with `thread_local!` refcounted slab `Store`, iterative release, tombstone maps, `serde_json` (bounded depth `128`), cycle-safe `say_heap`, `kestrel_rt_finish()`, and friendly runtime errors. |
| [`crates/cli`](crates/cli) | `clap` CLI (`new`, `check [--json]`, `build [-o]`, `run`, `version`), module loader (`modules.rs`), pretty error formatter (`NO_COLOR`), bundled `lld-link.exe` driver (no `rustc` fallback in release builds), and DLL copy. |

---

## Documentation

- [`spec/grammar.md`](spec/grammar.md) — Lexical structure, EBNF grammar, semantics, ownership model, and runtime error rules.
- [`INSTALL.md`](INSTALL.md) — Step-by-step installation guide for the standalone Windows zip.
- [`packaging/windows/MANIFEST.md`](packaging/windows/MANIFEST.md) — Pinned versions, download sources, and verified licenses for bundled files.
- [`docs/PLAN.md`](docs/PLAN.md) — Milestone breakdown and crate-by-crate checklist.
- [`docs/DESIGN.md`](docs/DESIGN.md) — Value representation, ownership invariants, and crate contracts.

---

## License & Community

Kestrel is dual-licensed under either of:

- **[Apache License, Version 2.0](LICENSE-APACHE)**
- **[MIT License](LICENSE-MIT)**

at your option (see [LICENSE](LICENSE)).

- [LICENSE](LICENSE) · [CHANGELOG.md](CHANGELOG.md) · [CONTRIBUTING.md](CONTRIBUTING.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) · [SECURITY.md](SECURITY.md)

---

## Sponsors

<p align="center">
  If Kestrel interests you or you'd like to support its development, consider sponsoring.<br>
  Your support helps fund time, tooling, and testing hardware.
</p>

<p align="center">
  <a href="https://github.com/sponsors/jojin1709"><img src="https://img.shields.io/badge/Sponsor_on_GitHub-%E2%9D%A4-db61a2?style=for-the-badge&logo=githubsponsors&logoColor=white" alt="Sponsor on GitHub"></a>
  <a href="https://buymeacoffee.com/jojin1709"><img src="https://img.shields.io/badge/Buy_me_a_coffee-%E2%98%95-FFDD00?style=for-the-badge&logo=buymeacoffee&logoColor=black" alt="Buy me a coffee"></a>
</p>

---

<p align="center">
  <sub>Developed by <strong>JOJIN JOHN</strong> · <a href="mailto:jojinn1709@gmail.com">jojinn1709@gmail.com</a></sub>
</p>
