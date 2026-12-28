# AGENTS.md — Kestrel project rules and progress

## Project rules (apply to every change)

1. All files live inside `E:\project\kestrel`. Nothing outside that folder.
2. Rust cargo workspace. Build order: lexer → parser → types → ir → codegen → runtime → cli.
3. After each crate: `cargo fmt`, `cargo clippy`, `cargo test`. Fix everything before moving on.
4. After each completed step: `git commit`.
5. No stubs, no `TODO`/`FIXME` left in code, nothing presented as done that is not.
6. No `unwrap()` on user input; the compiler must never panic on bad code.
7. Errors: file, line, caret, plain-English reason, suggested fix. `check --json` gives machine-readable output.
8. Respect NO_COLOR; clean colors for CLI output.
9. Friendly, slightly playful messages, but always clear.
10. Later milestones (memory management, Resource Contracts, stdlib, web, AI agents, mobile, self-hosting) are out of scope until asked.
11. Git identity for commits in this repo: `jojin1709 <jojinn1709@gmail.com>` (never `jojin` or `jojin@local`). Verify with `git config user.name` / `git config user.email` before committing/pushing.

## Progress

- 2026-12-26: rule 1 done (cargo on PATH; MSVC Build Tools installed).
- 2026-12-26: `spec/grammar.md` and `docs/PLAN.md` written.
- 2026-12-26: workspace skeleton created (crates: logos, parser, types, ir, codegen, runtime, cli).
- 2026-12-26: `examples/hello.ks` created.
- 2026-12-26: lexer (`logos`) implemented with tests.
- 2026-12-26: parser implemented with tests (incl. precedence, statements, broken programs).
- 2026-12-26: type checker implemented with tests.
- 2026-12-26: IR lowering implemented with tests (string folding, jumps).
- 2026-12-26: runtime staticlib implemented (value table, string/arith/say, truthy).
- 2026-12-26: codegen implemented (Cranelift -> COFF object, exports `kestrel_entry`).
- 2026-12-26: CLI implemented (new/check/build/run, JSON errors, pretty errors, NO_COLOR).
- 2026-12-26: Milestone 1 acceptance verified: `kestrel run examples/hello.ks` prints `Hello, Jojin` and `5`.
- 2026-12-27: Fix 1 — source spans added through AST (Expr/Stmt/Span) and type checker; type errors report correct line/col/caret. Tests added.
- 2026-12-27: Fix 2 — runtime value table removed for primitives: int/float/bool are native Cranelift values (i64/f64/i64). Runtime keeps only ref-counted strings; strings freed via retain/release (concat consumes operands, say releases string arg, SetVar releases old string, ReturnVoid releases string locals).
- 2026-12-27: Fix 3 — lexer package renamed to `lexer` and now uses the `logos` crate for tokenization (with manual block-comment handling).
- 2026-12-27: Fix 4 — end-to-end tests added (compile+run .ks programs, compare output): hello, recursion (fib), float math, 10M-iteration loop, string concat in loop. Time and peak memory reported.
- 2026-12-27: fmt/clippy/test passing; committed.
- 2026-12-27: Verification fixes: restored dropped tests (lexer arrow/comparison; types assign-to-undeclared/binding-void/duplicate-var/missing-main/control-flow; runtime string-eq/say smoke). Added block scoping (variables cannot be used outside their block). Fixed string ownership (release all string locals on Return; refcounted GetVar/SetVar/Pop). Measured compiled .exe run time/memory separately (10k vs 1M dead-string concats show no dead-string growth).
- 2026-12-27: Milestone 2 design finalized and committed in `spec/grammar.md`, `docs/PLAN.md`, and `docs/DESIGN.md` (`let`/`var` only guards name reassignment; iterative release with 100k-deep test; direct struct self-containment rejected; `say()` prints structs/arrays cycle-safely).
- 2026-12-27: Milestone 2 (`lexer`): added `struct`, `for`, `in`, `[`, `]`, `.` tokens (plus `kind_name` entries in `parser` so the workspace builds cleanly) and 2 new lexer unit tests. All checks pass (45 tests).
- 2026-12-27: Milestone 2 (`parser`): added `StructDef`/`StructField`, `TypeName::Named`/`Array`, optional `: type` on `let`/`var`, `StmtKind::AssignPath`, `StmtKind::ForIn`, `ExprKind::StructLit`/`ArrayLit`/`Field`/`Index`, `allow_struct_lit` disambiguation (`if x { ... }` vs `Point { ... }`), lvalue validation, and `MAX_DEPTH = 128` nesting guard. Added minimal exhaustive match arms in `types` and `ir` so workspace builds cleanly. 5 new parser tests (50 tests total). All checks pass.
- 2026-12-27: Milestone 2 (`types`): added `Type::Struct`/`Array`, struct registration (duplicate struct/field/unknown type), direct self-containment cycle detection (allowing `[Node]` indirection), struct literal validation, homogeneous array checking + contextual empty `[]`, field/index read & write, `let` blocking name reassignment only (contents mutable through `let`/`var`/params), `len`/`push`/`say` builtins, `for-in` scoping & immutable loop var, and spanned diagnostics with hints. 7 new tests (57 tests total). All checks pass.
- 2026-12-27: Milestone 2 (`ir`): added `ValKind`, `ValType::Struct`/`Array` (`is_heap`, `val_kind`), `StructLayout`, `source_file` (`lower_with_file`), parallel `lines` per function, `NewStruct`/`GetField`/`SetField`/`NewArray`/`GetIndex`/`SetIndex`/`ArrayLen`/`ArrayPush`/`ReleaseVar`, declaration-order struct field lowering, `for-in` snapshot (handle + initial length), and block/loop exit heap cleanup. Removed temporary "not supported" arms from `ir`; added minimal exhaustive arms in `codegen`. 3 new IR tests (60 tests total). All checks pass.
- 2026-12-27: Milestone 2 (`runtime`): unified refcounted `Store` for strings/structs/arrays (handle `0` reserved, single free-list), `StructMeta`, **iterative** release (explicit work stack `Vec<i64>`), struct/array C ABI helpers (`struct_new/init_field/get/set`, `array_new/push_init/push/len/get/set`), iterative cycle-safe `say_heap` formatter (`<cycle>`), and `panic_div_zero`/`panic_oob` (friendly stderr with file:line, `exit(1)`). Added 4 runtime tests incl. 100k-deep chain (200k objects freed to `live_count == 0`), `a = a`, `a[0] = a[0]`, cycle formatting (64 tests total). All checks pass.
- 2026-12-27: Milestone 2 (`codegen`): registered struct metadata in `kestrel_entry`, embedded `__kestrel_src_file`, lowered all struct/array instructions (`MachMemFlags::new()` bitcast for `float` fields/elements), checked int `/` & `%` (`rhs == 0` and `i64::MIN / -1`), checked float `/` (`rhs == 0.0`), added `kestrel_rt_live_count` & `kestrel_rt_panic_overflow`, passed source file via `ir::lower_with_file`, and checked `KESTREL_CHECK_LEAKS=1` in the CLI shim. Added 3 E2E tests (structs/nested arrays/aliasing/self-assign, `for-in` + early return, OOB/div-zero/mod-zero/overflow errors with file, line, exit 1). All checks pass (67 tests total, zero live heap objects at exit).
- 2026-12-27: Milestone 2 complete: added `examples/structs.ks` and `examples/arrays.ks` with E2E tests, verified `check`/`check --json`/`build`/`run` Milestone 2 diagnostics, verified fresh clone `cargo test --all` works without manually building runtime first, and updated `README.md` and `docs/PLAN.md`.
- 2026-12-27: Review tasks 1 & 2 fixed: rejected float `%` (`types`/`codegen`), passed declared return type for `return []` (`ir`), rejected duplicate function/parameter names and missing return paths (`types`), and gated `-lmingwex`/`-lmsvcrt` on `cfg!(target_env = "gnu")` (`cli`). Added failing-first tests (75 tests total). All checks pass.
- 2026-12-28: `v0.1.1` pre-release published (`ec6881a`, 128 MB user stack, 100k call depth guard, 8 MB compiler thread for MSVC debug builds). CI 3/3 green; downloaded zip SHA-256 verified.
- 2026-12-28: Milestone 5 Stage 5.1 (`@limit(memory: ..., steps: ...)`) implemented across `lexer`, `parser`, `types`, `ir`, `runtime`, `codegen`, and E2E tests (103 tests passing, `fmt`/`clippy` clean). CI 3/3 green (`52331755457`).
- 2026-12-28: Milestone 5 Stage 5.2 (`@allow(fs.read: ..., fs.write: ..., net: ...)`) implemented across `parser`, `types`, `ir`, `runtime`, `codegen`, and E2E tests with tighten-only nesting and `..` path traversal rejection (106 tests passing, `fmt`/`clippy` clean). CI 3/3 green (`52334462857`).
- 2026-12-28: `v0.2.0` pre-release published (`840abb2`, Milestone 5 `@limit` + `@allow`), CI 3/3 green (`52336661445`), repo made PUBLIC, GitHub Pages & About updated, downloaded zip SHA-256 verified.
- 2026-12-28: Milestone 6 implemented: `pub fun` / `pub struct` module visibility (`lexer`/`parser`/`modules.rs`, backwards-compatible) and iterative `collect_cycles() -> int` root-counting + mark-sweep cycle collector (`runtime`/`types`/`ir`/`codegen`). 108 tests passing, `fmt`/`clippy` clean.
- 2026-12-28: Milestone 7 Stage 7.1 implemented: `args()`, `env(name) -> string !`, `time_ms() -> int`, `sleep(ms)`, `list_dir(path) -> [string] !`, `make_dir(path) -> !`, `delete_file(path) -> !` (pure Rust `std`, enforcing `@allow(fs.read / fs.write)`). 109 tests passing, `fmt`/`clippy` clean.
- 2026-12-28: Milestone 7 Stage 7.2 implemented: `http_get(url) -> string !` and `http_post(url, body) -> string !` over pure Rust `std::net::TcpStream` (`http://` only, zero new deps), actively enforcing `@allow(net: true / false)` with localhost E2E test (`110` tests total, `fmt`/`clippy` clean).
- 2026-12-28: CI green on `1e9efea` (`52344129633` 3/3 green). Milestone 8 `kestrel fmt [--check]` implemented in `crates/cli/src/fmt.rs` (`113` tests passing, `fmt`/`clippy` clean).

## Notes / deviations

- Codegen emits `kestrel_entry` and the CLI links by compiling a tiny Rust shim with `rustc` (passing the object + runtime staticlib). This avoids manual MSVC link-flag discovery while still producing a native exe.
- Ariadne was listed in the plan but the CLI uses a small built-in formatter to keep Windows-gnu builds simple (avoids `windows-sys` dlltool issue). Errors still show file/line/caret/message/hint and respect NO_COLOR.
- String memory management is explicit refcounting (not GC). Strings are freed when refcount reaches zero (concat consumes operands; say releases string arg; SetVar releases old string slot; Return/ReturnVoid release string locals). Runtime reuses freed string IDs.
