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

### Milestone 3 — modules/imports, error handling, and maps (design only, awaiting OK)

Full specification lives in `spec/grammar.md` (Section 7). No compiler code written yet.

Build order:

1. **`lexer`**
   - [ ] Add keywords: `import`, `as`, `fail`, `try`, `catch`, `or`.
   - [ ] Unit tests for new keywords and ensuring identifiers aren't split.

2. **`parser`**
   - [ ] Add `ImportDecl { path, alias, span }` to `Program`.
   - [ ] Extend `TypeName` with `Map(Box<TypeName>, Box<TypeName>)`, `Qualified(String, String)`, and `Fallible(Box<TypeName>)` (`T !` and `!`).
   - [ ] Add `StmtKind::Fail { expr }`.
   - [ ] Add `ExprKind::Try`, `ExprKind::Or`, `ExprKind::Catch`, `ExprKind::MapLit`, and module-qualified calls/struct literals (`mod.fn(...)`, `mod.Struct { ... }`).
   - [ ] Parser tests: imports, `as` alias, `T !` / `!`, `fail`/`try`/`or`/`catch`, map literals, empty `{}`, malformed syntax errors.

3. **Module loader (`cli` / workspace helper) & `types`**
   - [ ] Resolve relative `import` paths from the importing file's directory; canonicalize paths.
   - [ ] Detect **missing files**, **circular imports** (full chain `a.ks -> b.ks -> a.ks`), and **duplicate aliases**.
   - [ ] Cache diamond imports (loaded/checked/lowered once).
   - [ ] Check `T !` / `!`: force callers to handle via `try`, `or`, or `catch`; reject `fail`/`try` outside fallible functions; require `string` for `fail`; require exiting `catch` block; auto-wrap `return val` in `-> T !`.
   - [ ] Check `map[K, V]`: allow only `int`/`bool`/`string` keys; reject `float`/struct/array/map keys; contextual empty `{}`; `m[k]` returns `V !`; check `len`/`has`/`remove`/`keys` and `for k in m`.
   - [ ] Unit tests for every valid and invalid case (spanned diagnostics with hints).

4. **`ir`**
   - [ ] Mangle imported module symbols (`__mod<id>_<name>`) and register imported structs in `Program::structs`.
   - [ ] Add `ValType::Result(Box<ValType>)` and `ValType::Map(Box<ValType>, Box<ValType>)`.
   - [ ] Add instructions: `MakeOk`, `MakeErr`, `UnwrapOr`, `UnwrapTry`, `UnwrapCatch`, `NewMap`, `MapGet`, `MapSet`, `MapHas`, `MapRemove`, `MapLen`, `MapKeys`.
   - [ ] Lower `for k in m` by snapshotting the map handle and `keys(m)` array once before looping.
   - [ ] IR tests for symbol mangling, `try`/`or`/`catch` cleanup, and map lowering.

5. **`runtime`**
   - [ ] Add `HeapObj::Result` and `HeapObj::Map` (insertion-ordered `entries: Vec<(i64, i64)>` + `HashMap<MapKey, usize>`) to the `thread_local! RefCell<Store>` slab.
   - [ ] Extend **iterative** `release()` to push heap children of `Result` and `Map` (both heap keys and heap values).
   - [ ] Extend iterative cycle-safe `format_heap()` for `Map` (`{"k": v, ...}`).
   - [ ] Runtime tests: `Result` ok/err ownership, `Map` insert/overwrite/remove/order/self-assign, iterative release of nested maps/results, live count == 0.

6. **`codegen`**
   - [ ] Lower `Result` and `Map` instructions and register imported struct metadata in `kestrel_entry`.
   - [ ] Verify `try` error propagation releases all heap locals before returning the error `Result`.
   - [ ] Add codegen verifier test covering `Result` and `Map` ops.

7. **`cli` & end-to-end verification**
   - [ ] Add `examples/modules/`, `examples/errors.ks`, and `examples/maps.ks`.
   - [ ] E2E tests (with `KESTREL_CHECK_LEAKS=1` and `KESTREL_REPORT_PEAK_MEM=1`): imports, `as` alias, diamond import, missing file, circular import, `try`/`or`/`catch`/`fail`, `-> !`, maps, missing key, insertion order, mutating during `for-in`.
   - [ ] Update `README.md`, `AGENTS.md`, run `fmt`/`clippy`/`test`, commit, push, and verify green Windows MSVC CI.

### Later (only on request)

Visibility modifiers (`pub`), cycle collection / weak refs, Resource Contracts, stdlib,
web, AI agents, mobile, self-hosting; website/playground UI (Apple-style,
flat, spacious).

## Progress log

- 2026-12-26: rule 1 done (cargo on PATH; MSVC Build Tools installed).
- 2026-12-26: spec/grammar.md and this plan written.
- 2026-12-26: lexer (`logos`) and parser implemented with tests.
- 2026-12-26: type checker implemented with tests.
- 2026-12-26: design notes for ir/codegen/runtime/cli written in docs/DESIGN.md.
- 2026-12-27: Milestone 1 complete and verified (spans, native primitives, logos lexer, refcounted strings, block scoping, e2e tests).
- 2026-12-27: Milestone 2 design drafted in `spec/grammar.md` and `docs/PLAN.md` (structs, arrays, `for-in`, runtime bounds/div-zero checks, shared refcounted ownership). Awaiting approval before writing compiler code.
