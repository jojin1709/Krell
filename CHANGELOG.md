# Changelog

All notable changes to Kestrel are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and milestones are tracked sequentially during early development.

## [Unreleased]

---

## [0.13.0] — 2026-12-31

Milestone A, B, and C release delivering **WASM/WASI completion**, **generic enum payloads & cross-module rewriting**, **atomic getter retain**, **map growth `@limit(memory)` accounting**, and **opt-in automatic cycle collection (`KRELL_AUTO_GC=1`)**.

### Added
- **Milestone A — WASM/WASI Completion (`7e5dc8a`, `d3d7153`):** overflow-checked `__krell_alloc` (1–1,024 pages, safe `memory.grow`), string `Concat` with explicit `la + lb` overflow guard, exact bounds checks on `GetIndex`/`SetIndex`, open-addressed linear-probing maps (`NewMap`/`MapSet`/`MapGet`/`MapHas`/`MapLen`/`MapRemove` with tombstones and 0.70 load-factor resize), and `--target wasi` importing `wasi_snapshot_preview1::fd_write` for `say(str)` while `--target wasm32` keeps zero imports. Verified end-to-end in Node.js `v26.13.1`.
- **Milestone B — Generic Enum Payloads (`c13c332`, `d3d7153`):** mixed-kind & nested generic enum payloads (`Option[T]`, `Result[T, E]`, `Option[Box[string]]`) lowered to fixed-size `StructLayout` with typed slots (`__tag`, `__int`, `__float`, `__heap`), zero-initialized inactive slots, and unit-only enum backwards compatibility. Fixed cross-module rewriting (`ed.variants[*].payload` and alias-qualified `m.Option[int]`) in `modules.rs` and `parser`.
- **Milestone C.1 — Runtime Safety & Accounting (`8edc848`):** added `ShardedStore::get_and_retain` (ascending-order lock strategy closing read-unlock-retain races in `struct_get`/`array_get`/`map_get`), charged map capacity growth to `@limit(memory)` in `map_set_inner`, and added a fast `active_contract_count() == 0` guard in `ShardedStore::insert()`.
- **Milestone C.2 & C.3 — Opt-in Automatic Cycle Collection (`56400a6`, `933e50f`):** added `GcState` with container-only trigger (`Array`, `Struct`, `Map` — excludes `Str`/`Json`), `KRELL_AUTO_GC=0|1` (default `0`), `KRELL_GC_THRESHOLD` (default `4096`), `KRELL_GC_MAX_THRESHOLD` (default `1048576`), single-flight `in_progress` guard with RAII reset, reusable `GcScratch` buffers, `Weak<AtomicU64>` TLS drop flush for short-lived threads, adaptive threshold decay before unproductive backoff, exact post-collection `cur_live` snapshot, and a 5-run alternating release benchmark suite (`bench_auto_gc_suite`).

---

## [0.12.0] — 2026-12-31

Major language, tooling, WASM, performance, and AI/agent HTTP release delivering **generic structs & enums**, **`krell lsp` v3**, **`wasm32` Phase 2** (linear memory + bump allocator + fallible `-> T !` ABI), **`--release` / `-O` + incremental `.obj` cache**, and **custom HTTP headers + status inspection + `stdlib/sse.krl` & `stdlib/retry.krl`**.

### Added
- **Generic Structs & Enums (`ccf317d`):** monomorphized `struct Box[T]`, `struct Pair[A, B]`, `enum Option[T]`, `enum Result[T, E]` with `TypeName::Generic(name, args)`, arity diagnostics, and zero-leak Cranelift native codegen.
- **`krell lsp` v3 (`5bf357c`):** cross-module go-to-definition (`m.foo` → imported file), `textDocument/documentSymbol`, `textDocument/signatureHelp`, `textDocument/inlayHint`, and `textDocument/codeAction` quick fixes (`try`, `let`→`var`, `pub`).
- **`wasm32` Phase 2 (`76e512a`):** linear memory (`memory`), exported bump allocator (`__krell_alloc`), UTF-8 data section, struct/array memory ops, and fallible `-> T !` error ABI (`$err_slot` global) in `crates/codegen/src/wasm32.rs`; rebuilt `docs/krell_check.wasm`.
- **Compiler Performance & Release Mode (`9cf79cb`):** added `--release` / `-O` on `krell build` (Cranelift `opt_level = speed` + `enable_alias_analysis`), incremental native `.obj` caching in `.krell-cache/obj/`, and pre-allocated buffers in `ShardedStore::format_heap`.
- **AI/Agent HTTP Polish (`0b9225b`):** added `http_request_headers(method, url, body, headers) -> string !` and `http_last_status() -> int`, `ShardedStore::get_map_string_pairs`, reusable `stdlib/sse.krl` (`SseEvent`, `parse_event`, `is_done`), `stdlib/retry.krl` (`backoff_delay_ms`, `http_get_with_retry`, `http_post_with_retry`), and `examples/stdlib_ai_agent_test.krl`.
- **Open VSX Auto-Publish:** added an OIDC `publish-openvsx` job in `.github/workflows/ci.yml` triggered on `v*` release tags (no long-lived token required).

### Fixed
- **VS Code Extension README:** updated stale `krell-lang-0.8.0.vsix` reference in `editors/vscode/readme.md` to `0.12.0`.

---

## [0.11.1] — 2026-12-31

Feature-freeze hardening, test isolation, and documentation accuracy release. No new features.

### Fixed
- **Block `extern "C"` inside restricted functions (`@allow` / `@limit`):** added static fixed-point reachability check (`crates/types/src/restrictions.rs`) rejecting `extern "C"` calls inside any function annotated with `@allow` or `@limit` — directly or transitively through helpers, inline lambdas, `spawn`/`scope`/`race`, `map`/`filter`/`reduce`, and imported modules.
- **Test isolation in `krell-runtime`:** guarded all 21 `krell-runtime` unit tests with `test_store_guard()` and added a `Drop` guard to always clear `KRELL_TEST_MODE`, eliminating parallel test flakes.
- **Docs accuracy:** updated `docs/learn.html`, `docs/playground.html`, `README.md`, `INSTALL.md`, `docs/index.html`, and `spec/grammar.md` for `v0.11.1`, explicitly listing what does **not** work in each target/surface.

---

## [0.11.0] — 2026-12-30

AI-agent streaming, incremental tooling, FFI module ergonomics, and pure-compute WebAssembly build release adding **streaming HTTP/SSE** (`http_stream_open/next/close`), **per-module caching & incremental `krell check` / LSP**, **imported `extern "C"` merging + SQLite FFI & retry/backoff examples**, and **`krell build --target wasm32`**.

### Added
- **Streaming HTTP / SSE Client (`483b7cb`):** `http_stream_open(method, url, body) -> int !`, `http_stream_next(handle) -> string !`, and `http_stream_close(handle)` with per-stream locking, `Transfer-Encoding: chunked` decoding on `windows-gnu` (and native `ureq` streaming + HTTPS on other targets), preserved trailing `\n` so blank SSE separators stay distinct from EOF (`""`), 1 MiB line cap, `mock_http` support under `KRELL_TEST_MODE=1`, and per-chunk `@allow(net: ...)` + `@limit(steps/memory: ...)` enforcement.
- **Per-Module Caching & Incremental `krell check` / LSP (`0f04c40`):** zero-dep FNV-1a cache keys over compiler version, canonical module path, source bytes, `krell.toml`/`krell.lock` state, and sorted transitive import hashes. Adds `--no-cache` and `"cached":true|false` in `krell check --json`, plus in-memory `MemCheckCache` in `krell lsp` v2 with safe invalidation on edits, missing imports, and `didClose`.
- **Imported `extern "C"` Merging, SQLite FFI Example & Retry Helper (`0003cd6`):** `modules.rs` now preserves and deduplicates `extern "C"` declarations from imported modules. Added `examples/sqlite_ffi/` (`[link]` + `ptr` handle wrapper with leak-free cleanup) and `examples/retry/` (`backoff_delay_ms`, `http_get_with_retry` respecting `@limit` and never retrying `@allow` denials).
- **Minimal True `wasm32` Build Target (`68eef1a`):** `krell build --target wasm32` emits standalone WebAssembly 1.0 MVP binaries (`.wasm`, zero external deps) exporting pure/compute functions (`int`, `float`, `bool`, `void`, arithmetic, calls, `if`/`else`/`while`) and rejecting host-bound builtins (`fs`, `net`, threads, `extern "C"`, fallible functions, heap types) with clear compile errors.

---

## [0.10.0] — 2026-12-30

Systems interop, generics, and multi-threaded runtime scalability release adding **`extern "C"` FFI** with external library linking and opaque `ptr` handles, **monomorphized generic functions** (`fun name[T](...)`), and the production **16-shard `ShardedStore`** (**7.21× faster** under 8-thread contention).

### Added
- **Minimal C ABI FFI (`extern "C"`) (`4122a7a`):** top-level `extern "C" fun name(args...) -> T` declarations compiled via Cranelift `Linkage::Import` using the platform C calling convention (never passing Krell's hidden `err_out` pointer). Automatic temporary NUL-terminated UTF-8 C-string marshalling with immediate cleanup.
- **External Library Linking & Opaque `ptr` Handles (`292de87`, `d45da0a`):** repeatable `--link <lib>` and `--link-path <dir>` flags on `krell build` / `krell run` / `krell test`, `[link]` (`libs` / `paths`) in `krell.toml`, clear missing-library errors across `lld-link`, GNU `ld`, MSVC `LNK1181`, and macOS `clang`/`ld`, and non-heap opaque `ptr` type disallowed in integer arithmetic.
- **Monomorphized Generic Functions (`f7f9d39`):** `fun name[T, U](...) -> R` (including fallible `-> R !` and generic types inside `[T]` / `map[K, V]`) with call-site type inference, fixed-point nested instantiation, and conflict/arity/body diagnostics. Monomorphized in `krell-types` before IR/Cranelift codegen — zero boxing, exact `err_out` ABI, and exact RC refcounting.
- **Production 16-Shard `ShardedStore` (`b24e072`, `5c6b93f`, `2573a15`):** replaced the single global `Mutex<Store>` with a 16-shard deadlock-free slab allocator (`h & 15`, lock-free `AtomicI64` `live_count`, iterative cross-shard `release`, ascending-order cross-shard `collect_cycles`, exact `@limit(memory)` refunds). Measured **7.21× faster** (`491.96 ms → 68.24 ms`) across 8 threads × 20k alloc/retain/release cycles.

---

## [0.9.0] — 2026-12-30

Reliability, concurrency, and testing release adding **`@derive(json)` for structs**, **scoped/structured concurrency** (`scope`, `race`, `join_timeout`), **test-scoped `fs`/`net` mocking** on top of `@allow`, and **deterministic property-based testing** with shrinking and `krell test --json --seed`.

### Added
- **`@derive(json)` for Structs (`245d747`):** annotating a struct with `@derive(json)` validates supported field types (`int`, `float`, `bool`, `string`, `json`, nested `@derive(json)` structs) and synthesizes `u.to_json() -> json !` and `<Struct>_from_json(j: json) -> <Struct> !` reusing Krell's existing JSON builtins with zero leaks on error paths.
- **Scoped / Structured Concurrency (`dae9409`):** `scope(worker_or_lambda)` tracks and deterministically joins all spawned children on exit (normal return or unwind), `race(a, b) -> int` returns `0`/`1` and joins both workers before returning, and `join_timeout(handle, timeout_ms) -> bool !` adds deadline waits while preserving tighten-only thread-inherited `@limit`/`@allow` contracts.
- **Test-Scoped `fs`/`net` Mocking (`78de4f7`):** `mock_fs(path, content)`, `mock_http(url, response)`, and `mock_reset()` work strictly inside `krell test` (`KRELL_TEST_MODE=1`) for `file_exists`, `read_file`, `write_file`, `append_file`, `http_get`, and `http_post`. `@allow` checks always run before mock lookup so mocks never bypass denied capabilities, and calling `mock_*` outside `krell test` fails immediately.
- **Property-Based Testing & `krell test --json --seed` (`1750cca`):** deterministic `SplitMix64` generators (`prop_seed`, `prop_int`, `prop_float`, `prop_bool`, `prop_string`, `prop_int_array`), `prop_check_int` with automatic shrinking toward `0`, and `--json` / `--seed <u64>` flags on `krell test` emitting structured `property` failure metadata (`name`, `seed`, `cases`, `counterexample`).
- **Tooling Sync:** registered all new builtins in `crates/cli/src/modules.rs` and `crates/cli/src/lsp.rs`, and rebuilt `docs/krell_check.wasm` for the playground.

---

## [0.8.0] — 2026-12-30

Major language, performance, and cross-platform release with **26.9× faster `fib(35)`**, `impl` methods on structs and enums, inline lambdas with closure capture (`map`/`filter`/`reduce`, `spawn(fun() { ... })`), git dependencies with `krell.lock`, Linux/macOS release tarballs, a **full WebAssembly playground**, and the **"Learn Krell in 30 minutes"** guide.

### Added
- **Structs & Enums with Methods (`impl`):** `impl Point { fun dist(self) -> ... }` and `impl Light { fun label(self) -> string { ... } }` with bare `self` shorthand.
- **Inline Lambdas & Higher-Order Helpers:** `map(xs, cb)`, `filter(xs, cb)`, `reduce(xs, init, cb)` with outer-variable closure capture (free-variable parameter lifting, zero `codegen`/`runtime` bloat), plus `spawn(fun() { ... })`.
- **Exhaustive `match` Return Checking:** `types` now treats exhaustive enum and `bool` `match` statements as returning on all paths without requiring a dummy trailing `return`.
- **Git Dependencies & `krell.lock`:** `krell.toml` `[dependencies]` now supports `git = "..."` with `branch`, `tag`, and `rev` (cached under `.krell/deps/<name>`), pinned deterministically in `krell.lock`.
- **WebAssembly Playground v3 (`crates/wasm`):** zero-dependency `krell_check.wasm` running real `lexer`, `parser`, `types`, and an AST evaluator (`krell_check` + `krell_run`), with line-number gutter, red error-line highlighting, and `Tab` → 4 spaces.
- **Learn in 30 min & Benchmarks Pages:** live tutorial (`docs/learn.html`, 11 lessons + 11 CI-verified answers, 9 running in WASM) and honest reproducible benchmarks (`docs/benchmarks.html`, `benchmarks/`).
- **Linux & macOS Release Tarballs:** CI now builds, checksums, smoke-tests, and packages `krell-linux-x86_64.tar.gz` and `krell-macos-arm64.tar.gz` alongside Windows `x86_64`.

### Performance
- **26.9× faster `fib(35)` (23,755 ms → 883.6 ms):** replaced per-call global `Mutex` lock and Windows MinGW `emutls` lookups with a zero-TLS single-thread fast path (`HAS_SPAWNED_THREAD`), migrating seamlessly into TLS before the first `spawn()` while preserving `MAX_CALL_DEPTH`, stack traces, and `@limit(steps)`.

---

## [0.7.0] — 2026-12-30

Hardening release: accurate checked overflow errors, bounded/memoized regex matching with `@limit(steps)` accounting, incremental CSV parsing, plus `csv_parse`, `regex_match`/`regex_replace`, and `krell.toml` local path `[dependencies]`.

### Added
- **CSV & Regex Builtins:** `csv_parse(text: string) -> [[string]]`, `regex_match(pattern, text) -> bool`, and `regex_replace(pattern, text, replacement) -> string`.
- **Manifest Path Dependencies:** `krell.toml` now supports `[dependencies]` with local paths (`name = { path = "../dir" }` or `name = "../file.krl"`).

### Fixed & Hardened
- **Checked Integer Overflow Error Message:** `+`, `-`, `*`, and `i64::MIN / -1` all exit with code `1` and file:line reporting `integer overflow` (no longer falsely claiming `integer division overflow (i64::MIN / -1)` for `+`, `-`, and `*`).
- **Regex Safety & `@limit(steps)`:** capped patterns at `512` tokens, collapsed consecutive duplicate `*` atoms (e.g. `a*a*a*` → `a*`), added a 2 MB memoized `(token, index)` table to prevent pathological backtracking hangs, verified Unicode/Malayalam (`നമസ്കാരം`) handling, and wired `charge_builtin_step()` into `rx_match_from` and `rx_replace_all` so `@limit(steps)` counts regex work.
- **CSV Parsing Safety:** `krell_rt_csv_parse` now parses and inserts rows incrementally into `Store` (so `@limit(memory)` stops huge inputs while parsing) and charges `@limit(steps)` on every row and every 64 characters.
- **`krell run` bare entry filename:** fixed `cmd_run` to prepend `./` when launching a bare executable name in the current directory.

---

## [0.6.0] — 2026-12-29

### Added
- **Enums & Exhaustive `match`:** `enum` declarations (including `pub enum`), `Enum.Variant` tags (zero-heap native `i64`), `match` statements on enums, `int`, `string`, and `bool` with exhaustiveness checking and wildcard `_`.
- **f-String Interpolation:** Python-style `f"hi {name}, {n + 1}, {{braces}}"` strings (backwards-compatible with plain JSON strings) plus `str(string)` identity.
- **Built-in Test Runner (`krell test [path]`):** discovers and executes `*_test.krl` files with `KRELL_CHECK_LEAKS=1`, per-test timing, and pass/fail summary.
- **Project Manifest (`krell.toml`):** `[package]` config (`name`, `version`, `entry`); `krell new` scaffolds `krell.toml`, and `krell run`/`build`/`check` default to `entry` when omitted.
- **Networking & HTTP Server:** `http_serve(addr, body, max_requests) -> !` plus TCP socket builtins (`tcp_listen`, `tcp_accept`, `tcp_read`, `tcp_write`, `tcp_close`), actively enforcing `@allow(net: ...)`.
- **`krell lsp` v2 & VS Code Extension `0.6.0`:** added `hover`, `definition`, `completion`, and `formatting` providers wired into `jojin1709.krell-lang`.
- **Interactive Browser Playground:** pure HTML/CSS/JS preview at `https://jojin1709.github.io/Krell/playground.html`.
- **Checked Signed Integer Overflow (`+`, `-`, `*`):** uses Cranelift `sadd_overflow`/`ssub_overflow`/`smul_overflow` (exits cleanly with code `1` and file:line message instead of wrapping).
- **Cross-Platform CI:** added `ubuntu-latest` and `macos-latest` jobs alongside Windows MSVC (5/5 jobs green).

### Changed
- Renamed the CLI binary from `cli.exe` to **`krell.exe`** so `cargo install krell-cli` installs `krell` directly.
- Updated all 7 crates on crates.io (`krell-lexer`, `krell-parser`, `krell-types`, `krell-ir`, `krell-codegen`, `krell-runtime`, `krell-cli`) with README, keywords, and categories.

---

## [0.5.0] — 2026-12-29

Project rename from **Kestrel** to **Krell** (no new language features). Earlier entries below are preserved as history.

### Changed
- Renamed project branding, docs, site, and CI from **Kestrel** to **Krell** (formerly Kestrel).
- Renamed source file extension from `.ks` to **`.krl`** across examples, tests, specs, and editor tooling.
- Renamed binary and runtime artifacts: `krell.exe`, `krell_runtime.dll` / `.lib`, `krell-windows-x86_64.zip`.
- Renamed environment variables (`KRELL_CHECK_LEAKS`, `KRELL_REPORT_PEAK_MEM`), runtime ABI symbols (`krell_rt_*`), and codegen symbols (`krell_entry`, `krell_main_crt`, `__krell_src_file`).
- Updated VS Code extension to `krell-lang-0.5.0.vsix` (language ID `krell`, `krell.path`, `krell.runFile`, `krell.formatFile`, `krell-lsp`).

---

## [0.4.0] — 2026-12-29

Pre-release adding developer tooling, runtime stack traces, HTTPS/TLS, multi-threading, and per-thread-tree safety limits.

### Added
- **Tooling & Diagnostics:**
  - `kestrel fmt [--check] <file>` deterministic source formatter (4-space indent, LF newlines, comment/string-safe, idempotent).
  - `kestrel lsp` minimal stdio Language Server Protocol server.
  - Zero-allocation runtime stack traces (`kestrel_rt_call_enter_named`) on runtime errors.
- **Networking & Concurrency:**
  - **HTTPS/TLS** support in `http_get` / `http_post` via `ureq` (`native-tls` / Windows SChannel; zero OpenSSL DLLs, zero `vcruntime140.dll`). Gated on non-`windows-gnu` targets; `windows-gnu` keeps the `http://` fallback.
  - **Multi-threading** with thread-safe `OnceLock<Mutex<Store>>`, `spawn(worker)`, and `join(t)`.
- **Safety Limits & Hardening (not a secure sandbox):**
  - `@allow` permissions are inherited per thread via `thread_local!` `THREAD_PERMS` with an unpoppable floor (`THREAD_PERM_FLOOR`), plus canonicalized/UNC/device path hardening.
  - `@limit` resource contracts are enforced **per thread tree** via shared `Arc<Mutex<ContractFrame>>` budgets so spawned threads inherit and share the parent's remaining memory and step budget without creating extra budget; unrelated threads remain isolated.
  - Added 23 verified upstream license files in `LICENSES/` and updated `packaging/windows/MANIFEST.md`.
  - Added `docs/SECURITY_REVIEW.md` documenting findings and remaining known limits (including the filesystem check-then-open TOCTOU race).
  - **121 tests passing** across all 7 crates (Windows MSVC CI 3/3 green).

---

## [0.3.0] — 2026-12-28

### Added
- **Milestone 6 — Memory & Visibility:**
  - `pub fun` / `pub struct` module visibility (backwards-compatible when a module uses no `pub` declarations).
  - Iterative `collect_cycles() -> int` root-counting + mark-sweep cycle collector in `runtime`.
- **Milestone 7 — Standard Library & Networking (zero new dependencies):**
  - OS/CLI/directory builtins: `args()`, `env(name) -> string !`, `time_ms() -> int`, `sleep(ms)`, `list_dir(path) -> [string] !`, `make_dir(path) -> !`, and `delete_file(path) -> !` (enforcing `@allow(fs.read / fs.write)`).
  - Dependency-free HTTP/1.1 over `std::net::TcpStream`: `http_get(url) -> string !` and `http_post(url, body) -> string !` (`http://` only), actively enforcing `@allow(net: true / false)`.
- **Milestone 8 — Tooling:**
  - `kestrel fmt [--check] <file>` deterministic source formatter (4-space indentation, LF newlines, comment/string-safe, idempotent).
  - 113 tests passing across all 7 crates (Windows MSVC CI 3/3 green).

---

## [0.2.0] — 2026-12-28

### Added
- **Milestone 5 — Resource Contracts (Stage 5.1):**
  - `@limit(memory: ..., steps: ...)` annotations on functions with binary size literals (`B`/`KB`/`MB`/`GB`) and underscore-separated integers (`1_000_000`).
  - Runtime-enforced live `Store` heap-byte tracking (including `array_push` capacity growth) and call/loop step budgets with tighten-only nesting and zero loop-check instructions when unused.
  - Compile-time validation for allowed keys, duplicates, positive constants, and function-only placement.
- **Milestone 5 — File & Network Permissions (Stage 5.2):**
  - `@allow(fs.read: ..., fs.write: ..., net: ...)` annotations with dotted keys, tighten-only nesting, and normalized `..` path-traversal rejection.
  - Denied `read_file`/`write_file`/`append_file` return fallible `!` permission-denied errors; denied `file_exists` exits `1` with a friendly message.
  - Unannotated functions remain unrestricted; 106 tests passing across all 7 crates.

---

## [0.1.1] — 2026-12-28

### Changed
- Run user programs on a dedicated thread with a **128 MB virtual stack** (`kestrel_rt_run_entry` in `runtime`) so deep recursion works safely for both small and large stack frames.
- Raised `MAX_CALL_DEPTH` from `1,024` to **`100,000`** calls. Calls deeper than `100,000` still exit cleanly with code `1` and a friendly runtime error message.
- Removed duplicate entry shim code from `crates/cli/src/main.rs` so dev builds and standalone `lld-link.exe` builds share the exact same runtime entry path.
- Added end-to-end tests for 100,000 recursive calls with both small and large (16 live locals) stack frames, plus the `> 100,000` friendly error.

---

## [0.1.0] — 2026-12-28

First standalone Windows `x86_64` release candidate (no Rust, MinGW, or Visual Studio Build Tools required).

### Added
- **Standalone Windows Distribution (Option B):**
  - Prebuilt `kestrel.exe` and `kestrel_runtime.dll` (linked with `-C target-feature=+crt-static` — no `vcruntime140.dll` dependency).
  - Bundled pinned LLVM `19.1.7` `lld-link.exe` with verified upstream `LICENSES/` and `packaging/windows/MANIFEST.md`.
  - `kestrel build` copies `kestrel_runtime.dll` next to the output `.exe` and reports it; release builds refuse to fall back to `rustc`.
  - `INSTALL.md`, `kestrel --version` / `kestrel version`, bundled `examples/`, and `kestrel-windows-x86_64.zip.sha256`.
- **Milestone 4 — Core Builtins:**
  - Unicode-aware string builtins: `len(s)`, `substr(s, start, count)`, `trim`, `to_upper`, `to_lower`, `contains`, `starts_with`, `ends_with`, `replace`, fallible `split` (errors on empty separator), `parse_int`, and `parse_float`.
  - Math & numeric conversions: `abs`, `min`, `max`, `floor`, `ceil`, `round`, `pow`, `sqrt` (returns `NaN` for negatives), `to_float`, and fallible `to_int`.
  - File I/O & keyboard input: `read_file`, `write_file`, `append_file`, `file_exists`, and `input(prompt)` (all file/input errors via `!`).
  - JSON via `serde_json`: opaque `json` type with `json_parse`, `json_stringify`, builders, typed getters, deep-copy `json_set`/`json_push` (no cycles), and `MAX_JSON_DEPTH = 128`.
- **Usability Fixes:**
  - Restored `MAX_DEPTH = 128` on an 8 MB parser thread and parsed `else if` chains iteratively.
  - Added short-circuiting `&&` and `||`, `str(x)`, `pop(xs)`, `remove_at(xs, i)`, non-diverging void `catch`, `build -o <path>`, and caret fix on void `catch` bindings.
  - Switched `map` `remove()` to tombstone slots (amortized `O(1)`, preserving insertion order).
  - Added `examples/todo/` multi-file app and `examples/config.ks`.

### Fixed
- Preserved operand stack across basic-block boundaries in codegen using Cranelift SSA block parameters (fixes branching expressions inside calls, literals, `push()`, index/field ops, and binary ops).
- Fixed trailing jump target past end of function when a void function ends with a returning `catch`/`if`.
- Removed `known_strings` constant folding after it caused shadowing and `while`-loop stale-folding bugs.
- Fixed Windows-GNU math link order (`-lmingwex -lmsvcrt -lmingwex`).

### Known Limits
- Windows `x86_64` only; single-threaded runtime.
- Pure reference counting does not collect reference cycles (acyclic data frees immediately with zero leaks).
- `sqrt()` returns `NaN` for negative inputs.

### Earlier Landing Page & Community Additions

### Added
- Editorial landing page for GitHub Pages (`docs/index.html`, `docs/style.css`, `docs/script.js`) with interactive code showcase tabs, copy buttons, compiler architecture diagram, and responsive layout.
- Custom rust-amber SVG Kestrel emblem (`docs/assets/emblem.svg`) across the website and `README.md`.
- Dual licensing under MIT and Apache 2.0 (`LICENSE`, `LICENSE-MIT`, `LICENSE-APACHE`), plus `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `SECURITY.md`, and `.github/FUNDING.yml`.

### Removed
- Replaced legacy `docs/assets/logo.jpg` with `docs/assets/emblem.svg`.

---

## [Milestone 3] — 2026-12-27

### Added
- **Explicit Error Handling (`Stage 3.1`)**
  - Fallible function types (`-> T !` and `-> !`) using a hidden `err_out: *mut i64` parameter with zero heap allocation on the success path.
  - `fail`, `try`, short-circuiting `or`, and `catch err { ... }` syntax across all compiler crates.
  - `main() -> !` support (prints the error to `stderr` and exits with code `1`).
  - Compile-time enforcement that fallible results are never silently ignored.
- **Maps (`Stage 3.2`)**
  - Insertion-ordered `map[K, V]` with `int`, `bool`, and `string` keys.
  - Zero-allocation fallible lookup (`m[k]`), plus `has`, `remove`, `keys`, and `len` builtins.
  - Snapshotted `for k in m` iteration and `examples/maps.ks`.
- **Modules & Imports (`Stage 3.3`)**
  - `import "path.ks" [as alias]` with relative path resolution and diamond-import caching.
  - Circular import chain detection and duplicate alias diagnostics.
  - Multi-file example in `examples/modules/`.

### Fixed
- Lowered parser recursion guard to `MAX_DEPTH = 64` to stay safely within Windows debug thread stack limits.
- Removed accidentally tracked binary `examples/modules/main.exe`.
- Updated `README.md` with Milestone 3 status, examples, and Windows MSVC CI badge.

---

## [Review & Hardening] — 2026-12-27

### Added
- Senior compiler architecture review and baseline benchmarks (`docs/REVIEW.md`).
- `else if`, `break`, and `continue` with proper heap cleanup across exited scopes and nested loops.
- Peak working-set memory reporting inside the compiled program shim (`KESTREL_REPORT_PEAK_MEM=1`).
- Cranelift codegen verifier unit tests.
- GitHub Actions CI workflow (`.github/workflows/ci.yml`) running `fmt`, `clippy`, and `cargo test --all` on `windows-latest` (MSVC).

### Changed
- **Performance:** Switched runtime storage to a `thread_local! RefCell<Store>` 1-indexed `Vec` slab with zero-clone `concat`, `str_eq`, and `say_string` (~3×–4× faster on array and string benchmarks).

### Fixed
- Rejected float `%`, preserved declared return type for `return []`, rejected duplicate function/parameter names, and enforced return paths on all non-void branches.
- Gated `-lmingwex`/`-lmsvcrt` linker flags on `cfg!(target_env = "gnu")` so both Windows GNU and MSVC link cleanly.
- Keyed `known_strings` by slot ID to avoid stale tracking across assignments.
- Eliminated parallel test filename collisions in end-to-end tests.

---

## [Milestone 2] — 2026-12-27

### Added
- Struct definitions (`struct`), field read/write, and direct self-containment cycle detection.
- Homogeneous array literals (`[T]`), contextual empty `[]`, index read/write, `len`, `push`, and snapshotted `for-in` loops.
- `let`/`var` semantics: `let` blocks name reassignment while allowing mutation of struct/array contents through shared references.
- Unified reference-counted runtime `Store` with **iterative** release (verified on a 100,000-deep chain) and cycle-safe `say()` formatting (`<cycle>`).
- Checked runtime errors with file and line (exit code `1`, never a crash) for array out-of-bounds, int/float divide by zero, int modulo by zero, and `i64::MIN / -1`.
- Leak verification via `KESTREL_CHECK_LEAKS=1` in end-to-end tests.
- `examples/structs.ks` and `examples/arrays.ks`.

---

## [Milestone 1] — 2026-12-26

### Added
- Seven-crate Rust workspace: `lexer`, `parser`, `types`, `ir`, `codegen`, `runtime`, `cli`.
- `logos`-based lexer with spans, comments, and string escapes.
- Recursive-descent + Pratt parser producing spanned ASTs.
- Type checker for `int`, `float`, `bool`, `string`, `let`/`var`, block scoping, `if`/`else`, `while`, and functions.
- Linear stack-based IR lowering with string folding and block cleanup.
- Cranelift (`cranelift-object`) native `x86_64` COFF code generation with native primitives and refcounted strings.
- CLI (`new`, `check [--json]`, `build`, `run`) with friendly caret diagnostics honoring `NO_COLOR`.
- `examples/hello.ks` and initial end-to-end test suite.
