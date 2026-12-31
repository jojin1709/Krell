<p align="center">
  <img src="docs/assets/emblem.svg" width="108" height="108" alt="Krell Logo" />
</p>

<h1 align="center">Krell</h1>

<p align="center"><em>A beginner-friendly, fast, memory-safe programming language that compiles to native code (formerly Kestrel).</em></p>

<p align="center"><em>Written in pure Rust with a Cranelift backend — no VM, no garbage collector, no semicolons.</em></p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust-orange?style=flat-square&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/Backend-Cranelift-30363d?style=flat-square" alt="Cranelift">
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-0078D6?style=flat-square" alt="Windows, Linux, macOS">
  <img src="https://img.shields.io/badge/Status-v0.12.0%20Latest-238636?style=flat-square" alt="Status">
  <a href="https://github.com/jojin1709/krell/actions/workflows/ci.yml"><img src="https://github.com/jojin1709/krell/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-30363d?style=flat-square" alt="License"></a>
  <br>
  <a href="https://github.com/jojin1709/krell"><img src="https://img.shields.io/github/stars/jojin1709/krell?style=social" alt="GitHub stars"></a>
  <a href="https://github.com/sponsors/jojin1709"><img src="https://img.shields.io/github/sponsors/jojin1709?style=social&label=Sponsor" alt="GitHub Sponsors"></a>
</p>

<p align="center">Pure Rust + Cranelift · Native executables · Structs, arrays &amp; maps · Explicit errors · Modules · File I/O &amp; JSON · Resource Contracts · No GC</p>

<p align="center">
  <a href="https://jojin1709.github.io/Krell/learn.html"><strong>Learn in 30 min</strong></a> ·
  <a href="https://jojin1709.github.io/Krell/benchmarks.html"><strong>Benchmarks</strong></a> ·
  <a href="https://jojin1709.github.io/Krell/playground.html"><strong>Try Playground</strong></a> ·
  <a href="spec/grammar.md">Language Spec</a> ·
  <a href="INSTALL.md">Install Guide</a> ·
  <a href="docs/PLAN.md">Build Plan</a> ·
  <a href="docs/DESIGN.md">Design Notes</a> ·
  <a href="examples/hello.krl">Hello</a> ·
  <a href="examples/structs.krl">Structs</a> ·
  <a href="examples/arrays.krl">Arrays</a> ·
  <a href="examples/maps.krl">Maps</a> ·
  <a href="examples/modules/main.krl">Modules</a> ·
  <a href="examples/todo/main.krl">Todo App</a> ·
  <a href="examples/config.krl">JSON Config</a> ·
  <a href="https://github.com/jojin1709/krell/issues">Issues</a>
</p>

<p align="center">Made in India 🇮🇳 by <a href="https://github.com/jojin1709">JOJIN JOHN</a> · <a href="https://github.com/sponsors/jojin1709">❤️ Sponsor me</a> · <a href="https://www.linkedin.com/in/jojin-john/">LinkedIn</a></p>

---

## Why Krell

- **Clean, Readable Syntax** — Small keyword surface, type inference for `let`/`var`, no semicolons, `struct`, `enum`/`match` (exhaustive return checking), `impl` methods (structs & enums with `self` shorthand), inline closures with outer-variable capture for `map`/`filter`/`reduce`, `spawn(fun() { ... })`, `f"..."` string interpolation, `map`, `import`, `for-in`, `if`/`else if`/`else`, `while`, `break`, `continue`, short-circuiting `&&`/`||`, and `str()`.
- **Explicit Error Handling (No Hidden Exceptions)** — Fallible functions (`-> T !` / `-> !`) use a hidden `err_out` pointer with **zero heap allocation on the success path**. Callers handle errors with `try`, short-circuiting `or`, or `catch err { ... }` (void `-> !` calls may fall through after `catch`). `main() -> !` prints the error and exits `1`.
- **Native Speed via Cranelift** — Compiles straight to native `x86_64` COFF object code and links with bundled `lld-link.exe` against `krell_runtime.dll` (no interpreter, VM, or external C toolchain required in release builds).
- **No Stop-the-World GC by Default** — `int`, `float`, and `bool` are native Cranelift values (`i64`/`f64`/`i64`). Heap values (`string`, `struct`, `[T]`, `map[K, V]`, `json`) live in a production 16-shard reference-counted `ShardedStore` with atomic getter retain, **iterative** release (verified at 100,000+ depth), manual `collect_cycles()`, and opt-in automatic cycle collection (`KRELL_AUTO_GC=1`, default `0`).
- **Checked Runtime Errors & Stack Traces** — Array out-of-bounds, `pop()` on empty array, `remove_at()` out-of-bounds, `substr()` out-of-range, integer/float divide by zero, integer modulo by zero, checked signed integer overflow (`+`, `-`, `*`, and `i64::MIN / -1`), and excessive recursion (`MAX_CALL_DEPTH = 100,000` on a 128 MB user stack) print a friendly message with file, line, and zero-allocation runtime stack trace, and exit with code `1`.
- **Friendly Compile Diagnostics** — Invalid syntax and type errors report file, line, column, caret, plain-English explanation, and a suggested fix, with `MAX_DEPTH = 128` on an 8 MB parser thread. Supports `NO_COLOR` and `--json` for tooling.
- **Milestone 4 Standard Builtins** — Unicode-aware string functions (`len`, `substr`, `trim`, `to_upper`, `to_lower`, `contains`, `starts_with`, `ends_with`, `replace`, fallible `split`, `parse_int`, `parse_float`), math & conversions (`abs`, `min`, `max`, `floor`, `ceil`, `round`, `pow`, `sqrt`, `to_float`, fallible `to_int`), file I/O (`read_file`, `write_file`, `append_file`, `file_exists`), keyboard `input()`, and `serde_json` JSON (`json` type).
- **Safety Limits (`@limit` & `@allow`) — not a secure sandbox** — `@limit(memory: 64MB, steps: 1_000_000)` enforces live heap-byte and call/loop step budgets **per thread tree** (spawned threads share the parent's remaining `Arc<Mutex<ContractFrame>>` budget; zero extra loop instructions when unused; tighten-only nesting). `@allow(fs.read: "data/", fs.write: false, net: false)` enforces tighten-only, thread-inherited file and network permissions with path normalization and UNC/device rejection. These are guardrails against accidental bugs, not a secure sandbox against untrusted code.
- **Streaming, Incremental Tooling, FFI & WASM/WASI (`v0.12.0+`)** — generic structs & enums (including mixed-kind & nested **enum payloads** like `Option[Box[string]]` and cross-module `m.Option[int]`), streaming HTTP/SSE (`http_stream_open`, `http_stream_next`, `http_stream_close`) with per-chunk `@allow`/`@limit` checks, custom HTTP headers & status (`http_request_headers`, `http_last_status`), per-module caching & incremental `krell check` (`--no-cache`, `"cached"` in `--json`) + LSP v3, `--release` / `-O` + `.krell-cache/obj/`, **`krell build --target wasm32` & `--target wasi`** (linear memory, overflow-checked `__krell_alloc`, string concat, structs, bounds-checked arrays, open-addressed maps, fallible `-> T !`, WASI `fd_write`), `extern "C"` C ABI FFI, `[link]` / `ptr` handles, 16-shard `ShardedStore` with opt-in auto-GC, `@derive(json)`, scoped concurrency (`scope`, `race`, `join_timeout`), test-scoped `fs`/`net` mocking, property-based testing, `krell fmt`, and the WebAssembly browser playground.
- **Simple, Modular Workspace** — Eight focused Rust crates (`lexer` → `parser` → `types` → `ir` → `codegen` → `runtime` → `wasm` → `cli`).

---

## Examples

### Hello (`examples/hello.krl`)

```krell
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

```krell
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

More examples: [`examples/structs.krl`](examples/structs.krl), [`examples/arrays.krl`](examples/arrays.krl), [`examples/maps.krl`](examples/maps.krl), [`examples/modules/main.krl`](examples/modules/main.krl), [`examples/todo/main.krl`](examples/todo/main.krl), and [`examples/config.krl`](examples/config.krl).

### Resource Contracts & Permissions (Milestone 5)

```krell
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

### Use Krell (no Rust, MinGW, or Visual Studio needed)

Download **`krell-windows-x86_64.zip`** (or Linux/macOS `.tar.gz` + `.sha256` checksums) from the **[`v0.12.0` release](https://github.com/jojin1709/Krell/releases/tag/v0.12.0)** and unzip it — nothing else to install:

```powershell
.\krell.exe --version
.\krell.exe run examples\hello.krl
.\krell.exe build examples\hello.krl -o my_app.exe
.\my_app.exe
```

> **Note on distributing built apps:** `krell build` automatically copies `krell_runtime.dll` next to your output `.exe`. Keep `krell_runtime.dll` in the same folder when sharing the executable. See [INSTALL.md](INSTALL.md) for full details.

### Install via crates.io (Rust users)

```powershell
cargo install krell-cli
```

### Build from source (requires Rust)

> **Requirements:** Rust toolchain (`cargo` / `rustc`). On Windows, either `x86_64-pc-windows-msvc` (with VS Build Tools) or `x86_64-pc-windows-gnu` works. Dev/debug builds use `rustc` as the linker fallback when bundled `tools\lld-link.exe` is not present; release builds never fall back to `rustc`.

```powershell
# Run the full test suite (all 8 crates + E2E tests)
cargo test --all

# Check a file (pretty diagnostics, or pass --json)
cargo run -p cli -- check examples/structs.krl
cargo run -p cli -- check --json examples/arrays.krl

# Compile and run examples as native executables
cargo run -p cli -- run examples/hello.krl
cargo run -p cli -- run examples/structs.krl
cargo run -p cli -- run examples/arrays.krl
cargo run -p cli -- run examples/maps.krl
cargo run -p cli -- run examples/modules/main.krl
cargo run -p cli -- run examples/todo/main.krl
cargo run -p cli -- run examples/config.krl
```

### CLI Commands

| Command | Description |
| --- | --- |
| `krell new <name>` | Create a new project folder with a starter `hello.krl` file. |
| `krell check [--json] <file>` | Lex, parse, load imports, and type-check a file without emitting an executable. |
| `krell build [-o <path>] <file>` | Compile to native object code, link `<name>.exe` (or `<path>`), and copy `krell_runtime.dll` next to it (when using the bundled toolchain). |
| `krell run <file>` | Build and execute the resulting native executable (`KRELL_CHECK_LEAKS=1` checks zero live heap objects; `KRELL_REPORT_PEAK_MEM=1` prints peak working set MB). |
| `krell test [path]` | Discover and run `*_test.krl` files with `KRELL_CHECK_LEAKS=1`, reporting pass/fail timings. |
| `krell fmt [--check] <file>` | Format a `.krl` source file in place (4-space indent, LF newlines, idempotent) or check formatting in CI. |
| `krell lsp` | Run the stdio Language Server Protocol server (diagnostics, hover, definition, completion, formatting). |
| `krell version` / `--version` | Print the Krell version (`krell 0.12.0`). |

### VS Code Extension

Install **`jojin1709.krell-lang`** from the **[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=jojin1709.krell-lang)** or **[Open VSX](https://open-vsx.org/extension/jojin1709/krell-lang)** (VSCodium / Cursor / Windsurf), or download `krell-lang-0.12.0.vsix` from [`editors/vscode/`](editors/vscode):

```powershell
code --install-extension jojin1709.krell-lang
```

Includes syntax highlighting, snippets, live errors, hover, go-to-definition, completion, Format Document (`krell lsp`), **Krell: Run File**, and **Krell: Format File**. Set `krell.path` in Settings if `krell.exe` is not on your `PATH`. See [`editors/vscode/README.md`](editors/vscode/README.md).

---

## Known Limitations

- **Recursion depth limit**: User programs run on a dedicated 128 MB stack thread. Calls nested deeper than `100,000` frames (`MAX_CALL_DEPTH = 100,000`) exit cleanly with code `1` and a friendly runtime error message instead of overflowing the OS stack.
- **Reference cycles**: Acyclic data is freed immediately when refcounts reach zero. Unreachable reference cycles are reclaimed by manual `collect_cycles()`, or automatically when opt-in **`KRELL_AUTO_GC=1`** is set (configurable via `KRELL_GC_THRESHOLD`, default `4096`, and `KRELL_GC_MAX_THRESHOLD`, default `1048576`; default is `KRELL_AUTO_GC=0` because full-heap scans add measurable overhead on large live heaps). `say()` detects cycles safely and prints `<cycle>`. (JSON values are deep-copied, so they cannot form cycles.)
- **Direct struct self-containment**: `struct A { next: A }` (or mutual direct cycles `A -> B -> A`) is a compile error. Use array indirection (`[Node]`).
- **`@allow` / `@limit` are safety limits, not a secure sandbox**: They guard against runaway budgets and accidental file/network access within a thread tree, but do not provide OS-level isolation (for example, filesystem checks have a check-then-open TOCTOU race). See [`docs/SECURITY_REVIEW.md`](docs/SECURITY_REVIEW.md).
- **`sqrt()` on negatives**: Returns `NaN` (standard IEEE 754 behavior).
- **Platform & TLS**: Full native E2E tests pass on **Windows `x86_64`**, **Linux `x86_64`**, and **macOS `arm64`** on the production 16-shard `ShardedStore`. Prebuilt binaries ship for Windows `x86_64`, Linux `x86_64`, and macOS `arm64` via GitHub Releases (plus `krell build --target wasm32` for pure/compute `.wasm` modules). HTTPS/TLS uses `native-tls` (SChannel on Windows MSVC, OpenSSL on Linux, Security.framework on macOS); `windows-gnu` source builds fall back to plain `http://`.
- **What does NOT work in each target**:
  - **Restricted functions (`@allow` / `@limit`)**: cannot call `extern "C"` (directly or via helpers, lambdas, `spawn`/`scope`/`race`, or imported modules) — rejected at compile time.
  - **`krell build --target wasm32` / `--target wasi`**: supports compute, linear memory (1–1,024 pages, overflow-checked `__krell_alloc`), string concat (with overflow guard), structs, bounds-checked arrays (`GetIndex`/`SetIndex`), open-addressed maps (tombstones + 0.70 resize), fallible `-> T !`, and WASI `fd_write` for `say(str)` (`--target wasm32` keeps zero imports). Does **not** support `fs`, `net`, threads, `extern "C"`, `json`, `ptr`, or `say(int/float/bool)` on WASI yet.
  - **Browser Playground (`playground.html`)**: no `fs`, JSON, HTTP/HTTPS/SSE, TCP, threads, `extern "C"`, `mock_*`/`prop_*`, `csv_parse`/`regex_*`, multi-file imports, or runtime `@limit`/`@allow` enforcement.

---

## Milestones

| Milestone | Scope | Status |
| --- | --- | --- |
| **Milestone 1** | Pipeline + `hello.krl`: `int`, `float`, `bool`, `string`, `let`/`var`, block scoping, `if`/`else`, `while`, functions, `say()`, refcounted strings, CLI, E2E tests. | **Done** |
| **Milestone 2** | Structs & arrays: struct defs/literals/field access, array literals/indexing/`len`/`push`, `for-in` loops (snapshotted), `else if`, `break`/`continue`, iterative refcount release, cycle-safe `say()`, checked out-of-bounds & divide-by-zero runtime errors, `thread_local!` slab store, zero-leak E2E checks. | **Done** |
| **Milestone 3** | Explicit error handling (`T !`, `!`, `fail`, `try`, short-circuit `or`, `catch`, zero-alloc `err_out` ABI, `main() -> !`), insertion-ordered maps (`map[K, V]`, `has`/`remove`/`keys`/`len`, fallible `m[k]`), and relative modules/imports (`as` alias, diamond cache, circular import detection). | **Done** |
| **Milestone 4** | Unicode string builtins (`len`, `substr`, `trim`, `split`, `replace`, `parse_int`/`parse_float`), math (`abs`/`min`/`max`/`floor`/`ceil`/`round`/`pow`, `sqrt` returning `NaN` for negatives, `to_float`, fallible `to_int`), file I/O (`read_file`/`write_file`/`append_file`/`file_exists`), keyboard `input()`, and `serde_json` JSON (deep-copy, bounded depth `128`). | **Done** |
| **Milestone 5** | Resource Contracts (`@limit(memory: ..., steps: ...)`) with tracked live heap bytes, call/loop step budgets, zero loop overhead when unused, and tighten-only nesting; plus `@allow(fs.read: ..., fs.write: ..., net: ...)` with normalized `..` path-traversal rejection. | **Done** |
| **Milestone 6** | Module visibility (`pub fun` / `pub struct`, backwards-compatible) and iterative `collect_cycles() -> int` root-counting + mark-sweep cycle collector. | **Done** |
| **Milestone 7** | OS/CLI/directory stdlib (`args`, `env`, `time_ms`, `sleep`, `list_dir`, `make_dir`, `delete_file`) and dependency-free HTTP/1.1 (`http_get`, `http_post`, `http://` only) actively enforcing `@allow(net: ...)`. | **Done** |
| **Milestone 8** | Developer tooling: `krell fmt [--check] <file>`, minimal stdio `krell lsp`, runtime stack traces, HTTPS/TLS (`native-tls`), multi-threading (`spawn`/`join`), and per-thread-tree `@limit`/`@allow` safety limits. | **Done** |
| **Milestone 9 (`v0.9.0`)** | `@derive(json)` for structs, scoped concurrency (`scope`, `race`, `join_timeout`), test-scoped `fs`/`net` mocking (`mock_fs`, `mock_http`, `mock_reset`), and property-based testing with shrinking (`krell test --json --seed`). | **Done** |
| **Milestone 10 (`v0.10.0`)** | Minimal `extern "C"` C ABI FFI with `[link]` / `--link` / `--link-path` and opaque `ptr` handles, monomorphized generic functions (`fun name[T](...) -> R`), and production 16-shard `ShardedStore` (**7.21× faster** under 8-thread contention). | **Done** |
| **Milestone 11 (`v0.11.0`)** | Streaming HTTP/SSE (`http_stream_open/next/close`), per-module caching & incremental `krell check` (`--no-cache`, `"cached"` in `--json`) + LSP v2 cache invalidation, imported `extern "C"` merging + SQLite FFI & retry/backoff examples, and `krell build --target wasm32` pure-compute emitter. | **Done** |
| **Milestone 12 (`v0.12.0`)** | Generic structs & enums (`Box[T]`, `Option[T]`, `Result[T, E]`), `krell lsp` v3 (cross-module def, symbols, sighelp, inlay hints, quick fixes), `wasm32` Phase 2 (linear memory, `__krell_alloc`, fallible `-> T !` ABI), `--release` / `-O` + `.krell-cache/obj/`, and `http_request_headers` / `http_last_status` + `stdlib/sse.krl` & `stdlib/retry.krl`. | **Done** |
| **Post-`v0.12.0` (`master`)** | WASM/WASI completion (overflow-checked `__krell_alloc`, concat overflow guard, bounds-checked `SetIndex`, tombstone maps, `--target wasi` `fd_write`), generic enum payloads + cross-module `m.Option[int]` rewriting, atomic getter retain, map-growth `@limit(memory)` accounting, and opt-in auto-GC (`KRELL_AUTO_GC=1`, TLS drop flush, adaptive threshold backoff, 5-run benchmark suite). | **Done** |

---

## Architecture

```mermaid
flowchart LR
    SRC[".krl Source"] --> LEX["lexer (logos)"]
    LEX --> PAR["parser (AST + Spans)"]
    PAR --> TYP["types (Checker)"]
    TYP --> IR["ir (Stack IR)"]
    IR --> CG["codegen (Cranelift)"]
    CG --> LLD["lld-link.exe"]
    RT["krell_runtime.dll"] --> LLD
    LLD --> EXE["Native .exe (+ DLL)"]
    CLI["cli (clap)"] -. "orchestrates" .-> LEX
```

| Crate | Responsibility |
| --- | --- |
| [`crates/lexer`](crates/lexer) | `logos`-based tokenizer with `line`/`col` positions, comments, and string escapes. |
| [`crates/parser`](crates/parser) | Recursive-descent + Pratt expression parser on an 8 MB stack thread producing a spanned AST (`MAX_DEPTH = 128`, iterative `else if`). |
| [`crates/types`](crates/types) | Type checker with lexical block scoping, struct cycle detection, fallible error checking, maps, JSON, builtins, and spanned diagnostics. |
| [`crates/ir`](crates/ir) | Linear stack-machine IR with struct/array/map/JSON/error/I/O/math/string ops, `for-in` snapshot, block/loop-exit cleanup, and source lines (no string constant folding). |
| [`crates/codegen`](crates/codegen) | Cranelift (`cranelift-object`) lowering to native Windows/Linux/macOS objects (hidden `err_out` ABI, checked div/mod/overflow, `extern "C"` imports) plus zero-dep `wasm32` / `wasi` emitter (linear memory, `__krell_alloc`, concat, structs, arrays, maps, fallible ABI, WASI `fd_write`). |
| [`crates/runtime`](crates/runtime) | Rust `staticlib` + `cdylib` (`krell_runtime.dll`) with production 16-shard `ShardedStore`, atomic getter retain, iterative release, cross-shard `collect_cycles()` + opt-in auto-GC (`KRELL_AUTO_GC=1`), tombstone maps, `serde_json`, streaming HTTP/SSE, `mock_*`, `prop_*`, and friendly runtime errors. |
| [`crates/wasm`](crates/wasm) | Browser WebAssembly checker & preview runner (`docs/krell_check.wasm`) powering the live Playground. |
| [`crates/cli`](crates/cli) | `clap` CLI (`new`, `check [--json] [--no-cache]`, `build [--target wasm32] [--link] [-o]`, `run`, `test [--json] [--seed]`, `fmt`, `lsp`, `version`), incremental cache (`cache.rs`), module loader (`modules.rs`), pretty errors (`NO_COLOR`), and bundled `lld-link.exe` driver. |

---

## Documentation

- [`spec/grammar.md`](spec/grammar.md) — Lexical structure, EBNF grammar, semantics, ownership model, and runtime error rules.
- [`INSTALL.md`](INSTALL.md) — Step-by-step installation guide for the standalone Windows zip.
- [`packaging/windows/MANIFEST.md`](packaging/windows/MANIFEST.md) — Pinned versions, download sources, and verified licenses for bundled files.
- [`docs/PLAN.md`](docs/PLAN.md) — Milestone breakdown and crate-by-crate checklist.
- [`docs/DESIGN.md`](docs/DESIGN.md) — Value representation, ownership invariants, and crate contracts.

---

## License & Community

Krell is dual-licensed under either of:

- **[Apache License, Version 2.0](LICENSE-APACHE)**
- **[MIT License](LICENSE-MIT)**

at your option (see [LICENSE](LICENSE)).

- [LICENSE](LICENSE) · [CHANGELOG.md](CHANGELOG.md) · [CONTRIBUTING.md](CONTRIBUTING.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) · [SECURITY.md](SECURITY.md)

---

## Sponsors

<p align="center">
  If Krell interests you or you'd like to support its development, consider sponsoring.<br>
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
