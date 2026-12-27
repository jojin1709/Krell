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

### Milestone 2 — structs and arrays (design only, awaiting OK)

Scope: **structs and arrays only**. No compiler code written yet.

Design details live in `spec/grammar.md`. Build order:

1. **`lexer`**
   - [ ] Add keywords: `struct`, `for`, `in`.
   - [ ] Add symbols: `[` (`LBracket`), `]` (`RBracket`), `.` (`Dot`).
   - [ ] Unit tests for new tokens and positions.

2. **`parser`**
   - [ ] Extend `TypeName` to represent `Named(String)` and `Array(Box<TypeName>)`.
   - [ ] Add `StructDef { name, fields, span }` to `Program`.
   - [ ] Add optional `: type` annotation on `let` / `var` (`let xs: [int] = []`).
   - [ ] Add `StmtKind::ForIn { var_name, iterable, body, span }`.
   - [ ] Add general lvalue assignment (`AssignTarget`: var / field / index chain).
   - [ ] Add `ExprKind::StructLit`, `ExprKind::ArrayLit`, `ExprKind::Field`, `ExprKind::Index`.
   - [ ] Tests: struct defs, nested literals, chained `a[0].x`, `for-in`, empty array with annotation, malformed syntax errors.

3. **`types`**
   - [ ] Extend `Type` with `Struct(String)` and `Array(Box<Type>)`.
   - [ ] Register top-level `struct` definitions; reject duplicates, duplicate fields, and unknown field types.
   - [ ] Check struct literals (missing/unknown/duplicate fields, field type match).
   - [ ] Check array literals (homogeneous element types; empty `[]` requires expected type annotation/context).
   - [ ] Check field read/write and index read/write (`int` index, matching element type).
   - [ ] Check `struct` definitions for direct self-containment cycles (`struct A { next: A }`, or `A -> B -> A` without array indirection).
   - [ ] Allow field writes (`p.x = v`), index writes (`xs[i] = v`), and `push(xs, v)` through both `let` and `var` bindings (including function parameters); enforce `var` only for reassigning a variable name (`x = v`).
   - [ ] Check builtins `len(xs) -> int`, `push(xs, val) -> void`, and `say(x)` for any type including structs and arrays.
   - [ ] Check `for x in xs { ... }` (iterable is `[T]`, `x` is immutable `T` scoped to loop body).
   - [ ] Preserve `Span` on every diagnostic; add tests for all valid and invalid cases.

4. **`ir`**
   - [ ] Record `source_file: String` on `Program` and parallel `lines: Vec<usize>` on `FunctionInstr`.
   - [ ] Record `struct_defs` field layouts (name → ordered `(field_name, ValType)`).
   - [ ] Extend `ValType` with `Struct(usize)` (or `Struct`) and `Array` (plus helper `is_heap()`).
   - [ ] Add instructions:
     - `NewStruct { nfields, field_is_heap: Vec<bool> }`
     - `GetField { offset, is_heap }`
     - `SetField { offset, is_heap }`
     - `NewArray { len, elem_is_heap }`
     - `GetIndex { elem_is_heap }`
     - `SetIndex { elem_is_heap }`
     - `ArrayLen`
     - `ArrayPush`
     - `Release` (for discarding/exiting block-scoped heap locals)
   - [ ] Lower `for x in xs { ... }` using hidden local slots: snapshot `arr` (retained once), snapshot `len`, index `i = 0..len`, bind/release `x` each iteration, release `arr` on exit and early `return`.
   - [ ] Lower block-exit cleanup so heap locals declared in a block are released and zeroed when leaving the block (and on `Return` / `ReturnVoid`).
   - [ ] Update IR tests for structs, arrays, `for-in`, line tracking, and cleanup.

5. **`runtime`**
   - [ ] Unify `Store` to hold `HeapObj::Str(String)`, `HeapObj::Array { elem_is_heap, items }`, and `HeapObj::Struct { field_is_heap, fields }` with one handle space (handle `0` reserved as null) and one free-list.
   - [ ] Add generic `kestrel_rt_retain(h)` / `kestrel_rt_release(h)` with **iterative** release (explicit work stack `Vec<i64>`, no recursion) for arrays and structs.
   - [ ] Store `StructMeta` (type name, field names, `ValKind`s) and `ValKind` on arrays so `say()` formats structs/arrays cleanly (cycle-safe with `<cycle>`).
   - [ ] Add `kestrel_rt_array_new`, `kestrel_rt_array_get(h, idx, file_ptr, file_len, line)`, `kestrel_rt_array_set(h, idx, val, file_ptr, file_len, line)`, `kestrel_rt_array_len(h)`, `kestrel_rt_array_push(h, val)`.
   - [ ] Add `kestrel_rt_struct_new(struct_id)`, `kestrel_rt_struct_get(h, offset)`, `kestrel_rt_struct_set(h, offset, val)`.
   - [ ] Add `kestrel_rt_panic_div_zero(file_ptr, file_len, line)` and `kestrel_rt_panic_oob(file_ptr, file_len, line, idx, len)` printing friendly stderr message with file:line and calling `std::process::exit(1)`.
   - [ ] Runtime unit tests: refcount aliasing, iterative release of a **100,000-deep chain**, `say()` formatting on structs/arrays/cycles, ID reuse, self-assign safety.

6. **`codegen`**
   - [ ] Embed `program.source_file` as a local data symbol (`__kestrel_src_file`).
   - [ ] Declare new runtime externs and pass `(file_ptr, file_len, line)` where runtime errors can happen.
   - [ ] Emit checked `BinOp::Div` / `BinOp::Rem` (int `rhs == 0`, float `rhs == 0.0`, and `i64::MIN / -1` / `% -1` trap guard) calling `kestrel_rt_panic_div_zero`.
   - [ ] Lower struct/array IR instructions with retain-on-read, release-old-on-write, release-on-Pop, release-on-Return/ReturnVoid.
   - [ ] Pass `source_file` from `cli` into `ir::lower`.

7. **`cli` & end-to-end verification**
   - [ ] Pass input filename to `ir::lower`.
   - [ ] Add E2E tests:
     - struct create / read / write / nested struct
     - array literal / index read / index write / `len` / `push` / empty array `var xs: [int] = []`
     - `for-in` loop (including nested loops, early `return`, mutating array during iteration without UAF or infinite loop)
     - aliasing (`var b = a; b[0] = 99; say(a[0])` prints `99`; same for structs)
     - self-assignment (`a = a`, `a[0] = a[0]`, `p.x = p.x`)
     - dead arrays/structs/strings in a tight loop (no unbounded memory growth)
     - out-of-bounds read/write (negative and `>= len`) -> non-zero exit + friendly error with file & line
     - int divide by zero, int modulo by zero, float divide by zero -> non-zero exit + friendly error with file & line
   - [ ] Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all`, update `AGENTS.md`, commit.

### Later (only on request)

Memory management beyond refcounting (cycle collector / weak refs), Resource Contracts, stdlib,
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
