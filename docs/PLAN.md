# Kestrel — Build Plan

## Working rules (apply to all milestones)

1. Rust cargo workspace in `crates/`; crates built in dependency order:
   lexer → parser → types → ir → codegen → runtime → cli.
2. After each crate: `cargo fmt`, `cargo clippy`, `cargo test`; fix everything.
3. No stubs, no `unwrap()` on user input; the compiler must never panic on
   bad code. Errors use file, line, caret, plain-English reason, suggested
   fix; `--json` for machine-readable output.
4. All files live inside `E:\project\kestrel`.
5. No green/cyberpunk styling for any future UI (Apple-style, flat).
6. Commit after each step (git repo initialized at the project root).
7. Never delete a test without asking first. Ask before installing anything.

## Milestones

### Milestone 1 — pipeline + hello world (done)

- [x] Toolchain ready: cargo/rustc on PATH; MSVC Build Tools (cl.exe/link.exe).
- [x] Workspace `E:\project\kestrel` with crates: `lexer`, `parser`, `types`, `ir`, `codegen`, `runtime`, `cli`.
- [x] `lexer`: `logos`-based tokenizer, positions, comments, string escapes.
- [x] `parser`: recursive descent + Pratt expression parsing; AST with `Span`.
- [x] `types`: type checker (int/float/bool/string, let/var, block scoping, if/else, while, functions, inference, spanned diagnostics).
- [x] `ir`: linear stack-based IR with string folding and block scoping.
- [x] `codegen`: Cranelift (`cranelift-object`) → COFF object; native `i64`/`f64`/`i64` for primitives; refcounted string calls; exports `kestrel_entry`.
- [x] `runtime`: staticlib with refcounted string store, `concat`, `str_eq`, `say_*`.
- [x] `cli`: clap-based `new`, `check [--json]`, `build`, `run`; friendly error rendering honoring `NO_COLOR`.
- [x] `examples/hello.ks`; `kestrel run examples/hello.ks` prints `Hello, Jojin` and `5`.
- [x] End-to-end tests: hello, recursion (fib), float math, 10M loop + string concat, dead-string no-growth, string UAF cases.

### Milestone 2 — structs and arrays (done)

Scope: **structs and arrays only**. All 7 crates implemented, tested, and verified with `KESTREL_CHECK_LEAKS=1`.

Design details live in `spec/grammar.md`. Build order:

1. **`lexer`**
   - [x] Add keywords: `struct`, `for`, `in`.
   - [x] Add symbols: `[` (`LBracket`), `]` (`RBracket`), `.` (`Dot`).
   - [x] Unit tests for new tokens and positions.

2. **`parser`**
   - [x] Extend `TypeName` to represent `Named(String)` and `Array(Box<TypeName>)`.
   - [x] Add `StructDef { name, fields, span }` to `Program`.
   - [x] Add optional `: type` annotation on `let` / `var` (`let xs: [int] = []`).
   - [x] Add `StmtKind::ForIn { var_name, iterable, body, span }`.
   - [x] Add general lvalue assignment (`AssignPath`).
   - [x] Add `ExprKind::StructLit`, `ExprKind::ArrayLit`, `ExprKind::Field`, `ExprKind::Index`.
   - [x] Tests: struct defs, nested literals, chained `a[0].x`, `for-in`, empty array with annotation, malformed syntax errors, and `MAX_DEPTH = 128` nesting guard.

3. **`types`**
   - [x] Extend `Type` with `Struct(String)` and `Array(Box<Type>)`.
   - [x] Register top-level `struct` definitions; reject duplicates, duplicate fields, and unknown field types.
   - [x] Check struct literals (missing/unknown/duplicate fields, field type match).
   - [x] Check array literals (homogeneous element types; empty `[]` requires expected type annotation/context).
   - [x] Check field read/write and index read/write (`int` index, matching element type).
   - [x] Check `struct` definitions for direct self-containment cycles (`struct A { next: A }`, or `A -> B -> A` without array indirection).
   - [x] Allow field writes (`p.x = v`), index writes (`xs[i] = v`), and `push(xs, v)` through both `let` and `var` bindings (including function parameters); enforce `var` only for reassigning a variable name (`x = v`).
   - [x] Check builtins `len(xs) -> int`, `push(xs, val) -> void`, and `say(x)` for any type including structs and arrays.
   - [x] Check `for x in xs { ... }` (iterable is `[T]`, `x` is immutable `T` scoped to loop body).
   - [x] Preserve `Span` on every diagnostic; add tests for all valid and invalid cases.

4. **`ir`**
   - [x] Record `source_file: String` on `Program` and parallel `lines: Vec<usize>` on `FunctionInstr`.
   - [x] Record `struct_defs` field layouts (name → ordered `(field_name, ValType)`).
   - [x] Extend `ValType` with `Struct(usize)` and `Array` (plus helpers `is_heap()` and `val_kind()`).
   - [x] Add instructions: `NewStruct`, `GetField`, `SetField`, `NewArray`, `GetIndex`, `SetIndex`, `ArrayLen`, `ArrayPush`, `ReleaseVar`.
   - [x] Lower `for x in xs { ... }` using hidden local slots: snapshot `arr` (retained once), snapshot `len`, index `i = 0..len`, bind/release `x` each iteration, release `arr` on exit and early `return`.
   - [x] Lower block-exit cleanup so heap locals declared in a block are released and zeroed when leaving the block (and on `Return` / `ReturnVoid`).
   - [x] Update IR tests for structs, arrays, `for-in`, line tracking, and cleanup.

5. **`runtime`**
   - [x] Unify `Store` to hold `HeapObj::Str(String)`, `HeapObj::Array { elem_kind, items }`, and `HeapObj::Struct { struct_id, fields }` with one handle space (handle `0` reserved as null) and one free-list.
   - [x] Add generic `kestrel_rt_retain(h)` / `kestrel_rt_release(h)` with **iterative** release (explicit work stack `Vec<i64>`, no recursion) for arrays and structs.
   - [x] Store `StructMeta` (type name, field names, `ValKind`s) and `ValKind` on arrays so `say()` formats structs/arrays cleanly (cycle-safe with `<cycle>`).
   - [x] Add `kestrel_rt_array_new`, `kestrel_rt_array_push_init`, `kestrel_rt_array_push`, `kestrel_rt_array_len`, `kestrel_rt_array_get`, `kestrel_rt_array_set`.
   - [x] Add `kestrel_rt_struct_new`, `kestrel_rt_struct_init_field`, `kestrel_rt_struct_get`, `kestrel_rt_struct_set`.
   - [x] Add `kestrel_rt_panic_div_zero`, `kestrel_rt_panic_overflow`, and `kestrel_rt_panic_oob` printing friendly stderr message with file:line and calling `std::process::exit(1)`.
   - [x] Runtime unit tests: refcount aliasing, iterative release of a **100,000-deep chain**, `say()` formatting on structs/arrays/cycles, ID reuse, self-assign safety.

6. **`codegen`**
   - [x] Embed `program.source_file` as a local data symbol (`__kestrel_src_file`).
   - [x] Declare new runtime externs and pass `(file_ptr, file_len, line)` where runtime errors can happen.
   - [x] Emit checked `BinOp::Div` / `BinOp::Rem` (int `rhs == 0`, float `rhs == 0.0`, and `i64::MIN / -1` / `% -1` trap guard) calling `kestrel_rt_panic_div_zero` / `kestrel_rt_panic_overflow`.
   - [x] Lower struct/array IR instructions with retain-on-read, release-old-on-write, release-on-Pop, release-on-Return/ReturnVoid.
   - [x] Pass `source_file` from `cli` into `ir::lower_with_file`.

7. **`cli` & end-to-end verification**
   - [x] Pass input filename to `ir::lower_with_file`.
   - [x] Add E2E tests (structs, nested arrays, array of structs, `push`, `len`, `for-in`, early return, aliasing, self-assign, OOB, div/mod zero, float div zero, `i64::MIN / -1`).
   - [x] Add `examples/structs.ks` and `examples/arrays.ks`.
   - [x] Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all`, update `AGENTS.md`, `README.md`, commit, and push.

### Milestone 3 — errors, then maps, then imports

Full specification lives in `spec/grammar.md` (Section 7).
Work order: **1. Error handling → 2. Maps → 3. Modules/imports** (finish and test each end to end before starting the next).

#### Stage 3.1 — Error handling (`T !`, `!`, `fail`, `try`, `or`, `catch`)
- Calling convention: hidden last `err_out: *mut i64` parameter; **zero heap allocation on the success path** (`*err_out == 0`).
- `main() -> !` supported (prints error to `stderr` and exits `1`).
- `or` short-circuits (only evaluates `fallback` on error); no clash with any existing operator.
- Ignoring a fallible result is a compile error.
- [ ] `lexer`: add `fail`, `try`, `catch`, `or` keywords.
- [ ] `parser`: add `TypeName::Fallible(Option<Box<TypeName>>)`, `StmtKind::Fail`, `ExprKind::Try`, `ExprKind::Or`, `ExprKind::Catch`.
- [ ] `types`: enforce handling of all `T !` / `!` values, `fail`/`try` inside fallible functions only, `string` error payload, exiting `catch` block, `main() -> !`.
- [ ] `ir`: add `FunctionInstr::is_fallible`, `Fail`, `CallFallible` + `err_slot` handling for `try`, short-circuit `or`, and `catch`.
- [ ] `runtime`: add `kestrel_rt_panic_error(err_handle: i64) -> !`.
- [ ] `codegen`: hidden `err_out: *mut i64` param on fallible functions, `kestrel_entry` support for `main() -> !`, `try`/`or`/`catch` lowering with full heap cleanup.
- [ ] E2E tests (with `KESTREL_CHECK_LEAKS=1` + green MSVC CI).

#### Stage 3.2 — Maps (`map[K, V]`) — after 3.1 is complete
- `m[k]` uses the same `err_out: *mut i64` convention (zero heap allocation on hit).
- [ ] Implement across `parser`, `types`, `ir`, `runtime`, `codegen`, `cli`, and E2E tests.

#### Stage 3.3 — Modules / Imports (`import "..." [as alias]`) — after 3.2 is complete
- [ ] Implement across `lexer`, `parser`, module loader/`types`, `ir`, `codegen`, `cli`, and E2E tests.

### Milestone 4 — standard library & standalone packaging (done)

- [x] Stage 4.1: Unicode-aware string functions (`len`, `substr`, `trim`, `to_upper`, `to_lower`, `contains`, `starts_with`, `ends_with`, `replace`, fallible `split`, `parse_int`, `parse_float`).
- [x] Stage 4.2: Math & conversions (`abs`, `min`, `max`, `floor`, `ceil`, `round`, `pow`, `sqrt`, `to_float`, fallible `to_int`).
- [x] Stage 4.3: File I/O & keyboard input (`read_file`, `write_file`, `append_file`, `file_exists`, `input`).
- [x] Stage 4.4: JSON via `serde_json` (opaque `json` type, deep-copy `json_set`/`json_push`, `MAX_JSON_DEPTH = 128`).
- [x] Standalone Windows packaging (`lld-link.exe` + `kestrel_runtime.dll`, zero non-Windows DLL dependencies) — `v0.1.0` and `v0.1.1` pre-releases.

### Milestone 5 — Resource Contracts (**design only, awaiting approval**)

Full design lives in `spec/grammar.md` (Section 10). No compiler code yet.

#### Stage 5.1 — `@limit(memory: ..., steps: ...)` (done)
- Runtime-enforced memory (tracked live `Store` bytes) and step (function calls + loop back-edges) budgets with compile-time syntax/key/constant validation.
- Nested limits are **tighten-only** (inner cannot raise outer budget) and share accounting.
- Zero extra loop/call instructions when a program has no `@limit` annotations.
- Clear error reporting with file, line, function name, and exceeded limit (exit code `1`).
- Explicitly documents what **cannot** be proved statically (termination, exact OS RSS, wall-clock preemption inside Rust stdlib calls).
- [x] `lexer`: `@`, underscore integer literals, `B`/`KB`/`MB`/`GB` size literals.
- [x] `parser`: `Annotation` AST on functions.
- [x] `types`: validate `@limit` keys, positive constant bounds, function-only placement.
- [x] `ir`: `LimitContract` on functions + step-check markers (only when `has_limits`).
- [x] `runtime`: contract stack, live byte tracking, step decrement, friendly error + exit `1`.
- [x] `codegen`: contract push/pop and conditional step checks.
- [x] `cli` & E2E tests: step limit, memory limit, nested tighten-only, helper inheritance, zero-leak verification.

#### Stage 5.2 — File & Network Permissions (`@allow(...)`) (done)
- Capability annotations such as `@allow(fs.read: "data/", fs.write: false, net: false)` with tighten-only nesting and normalized `..` path traversal rejection.
- Denied `read_file`/`write_file`/`append_file` return fallible `!` permission-denied errors; denied `file_exists` exits `1` with a friendly message.
- Network capability flag is validated and stored (no networking stdlib APIs exist yet).
- Unannotated functions remain unrestricted so all Milestone 1–4 programs keep working.
- [x] `parser`, `types`, `ir`, `runtime`, `codegen`, and E2E tests (106 total).

### Milestone 6 — Memory & Visibility (done)
- [x] `pub fun` / `pub struct` module visibility (`lexer`, `parser`, `cli/src/modules.rs`; backwards-compatible when a module uses no `pub`).
- [x] Iterative `collect_cycles() -> int` root-counting + mark-sweep cycle collector (`runtime`, `types`, `ir`, `codegen`, `cli/src/modules.rs`), verified freeing unreachable `struct Node { children: [Node] }` cycles with `KESTREL_CHECK_LEAKS=1`.

### Milestone 7 — Standard Library & Networking (done)
- [x] Stage 7.1: `args()`, `env(name) -> string !`, `time_ms() -> int`, `sleep(ms)`, `list_dir(path) -> [string] !`, `make_dir(path) -> !`, `delete_file(path) -> !` (pure Rust `std`, enforcing `@allow(fs.read / fs.write)`).
- [x] Stage 7.2: `http_get(url) -> string !` and `http_post(url, body) -> string !` over `std::net::TcpStream` (`http://` only, zero new dependencies), actively enforcing `@allow(net: true / false)`.

### Milestone 8 — Tooling & DX (done)
- [x] `kestrel fmt [--check] <file>`: deterministic source formatter (4-space indent, LF newlines, comment/string-safe, idempotent; unit + E2E tests).
- [x] Zero-allocation runtime stack traces on errors (`kestrel_rt_call_enter_named`).
- [x] Minimal stdio LSP server (`kestrel lsp`) publishing live `textDocument/publishDiagnostics` (unit + stdio E2E tests).

### Later (only on request)

Multi-threading, HTTPS/TLS networking, Linux/macOS builds, web, AI agents, mobile,
self-hosting; website/playground UI (Apple-style, flat, spacious).

## Progress log

- 2026-12-26: rule 1 done (cargo on PATH; MSVC Build Tools installed).
- 2026-12-26: spec/grammar.md and this plan written.
- 2026-12-26: lexer (`logos`) and parser implemented with tests.
- 2026-12-26: type checker implemented with tests.
- 2026-12-26: design notes for ir/codegen/runtime/cli written in docs/DESIGN.md.
- 2026-12-27: Milestone 1 complete and verified (spans, native primitives, logos lexer, refcounted strings, block scoping, e2e tests).
- 2026-12-27: Milestone 2 design drafted in `spec/grammar.md` and `docs/PLAN.md` (structs, arrays, `for-in`, runtime bounds/div-zero checks, shared refcounted ownership). Awaiting approval before writing compiler code.
