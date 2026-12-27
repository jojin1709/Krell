# Kestrel — Senior Compiler Review

Date: 2026-12-27  
Scope: Entire workspace (`lexer`, `parser`, `types`, `ir`, `codegen`, `runtime`, `cli`), docs, and compiled Windows executables at Milestone 2 (`5c833e1`).  
No compiler code was modified for this review.

---

## 1. Weak Points (with file names)

### Correctness bugs & subtle semantic gaps

- **Float `%` silently executes float division (`fdiv`)** — [`crates/codegen/src/lib.rs:1045`](../crates/codegen/src/lib.rs)  
  `BinOp::Rem => (builder.ins().fdiv(lhs, rhs), Ty::Float)`. Either reject `%` on `float` in `crates/types/src/lib.rs` or call libm `fmod`.
- **Missing return-path completeness check** — [`crates/types/src/lib.rs:247-266`](../crates/types/src/lib.rs)  
  A function declared `-> int` can omit a `return` statement on some (or all) paths; `ir` silently inserts a fallback `0` / `""` / handle `0` ([`crates/ir/src/lib.rs:350-371`](../crates/ir/src/lib.rs)). For heap-returning functions (`-> Point`, `-> [int]`), returning handle `0` produces an `<empty>`/`<invalid>` handle at runtime instead of a compile error.
- **No duplicate function name detection** — [`crates/types/src/lib.rs:87-90`](../crates/types/src/lib.rs)  
  `funcs.insert(f.name.clone(), f.clone())` silently overwrites an earlier function with the same name.
- **Duplicate parameter names not checked** — [`crates/types/src/lib.rs:250-258`](../crates/types/src/lib.rs)  
  `fun f(x: int, x: int)` silently overwrites the first binding in scope.
- **`known_strings` keyed by variable name instead of slot ID** — [`crates/ir/src/lib.rs:152`](../crates/ir/src/lib.rs)  
  Shadowing a variable name in an inner block (`let a = "outer"; if true { let a = "inner"; say(a) }`) can clobber constant-folding state for the outer `a` (mitigated partially by `invalidate_known()` after control flow, but keying by slot ID removes the bug class entirely).
- **Hardcoded `windows-gnu` link flags despite MSVC docs** — [`crates/cli/src/main.rs:385-387`](../crates/cli/src/main.rs)  
  `link_exe()` unconditionally passes `-lmingwex` and `-lmsvcrt`. This works on this machine's `x86_64-pc-windows-gnu` host, but fails on `x86_64-pc-windows-msvc` (the default Rust install on Windows) and contradicts `AGENTS.md` / `docs/DESIGN.md`.
- **Single-byte/column assumption in CLI error rendering & missing EOF caret** — [`crates/cli/src/main.rs`](../crates/cli/src/main.rs)  
  `Span` carries `(line, col)` only (no end offset/length), so carets are always 1 character wide (`^`), and `types` diagnostics for `struct`/`return` sometimes point at the keyword or function name rather than the offending expression token.
- **No `break` / `continue` or `else if` syntax** — [`crates/parser/src/lib.rs`](../crates/parser/src/lib.rs)  
  Missing `else if` and `break`/`continue` is fine for Milestone 2, but will quickly show up as friction in real programs.
- **No `return` type expectation check in `ir` for `-> [T]`** — [`crates/ir/src/lib.rs:579`](../crates/ir/src/lib.rs)  
  `StmtKind::Return` calls `lower_expr_expect(e, None)` instead of passing the function's declared return type. Returning an empty `[]` from `fun empty() -> [int] { return [] }` type-checks, then IR lowers it with default `elem_kind: ValKind::Int` (works for `int`, **wrong `elem_kind` for `-> [string]` or `-> [Point]`**, causing a leak or wrong `say()` formatting!).
- **Division overflow error message says `i64::MIN / -1` even for `%`** — [`crates/runtime/src/lib.rs`](../crates/runtime/src/lib.rs)  
  Minor polish: `m % -1` triggers the same `format_overflow_error` message.

### Performance & architecture bottlenecks (no rewrite needed)

- **Global `Mutex<Store>` + `HashMap<i64, Entry>` on every heap op** — [`crates/runtime/src/lib.rs:55-68, 341-351`](../crates/runtime/src/lib.rs)  
  Every `array_get`, `array_push`, `struct_get`, `retain`, and `release` locks a global `Mutex` and hashes an `i64` handle. This dominates array and string runtime (see Section 3 — **~25× slower** than native integer loops). Switching `objects` to a `Vec<Option<Entry>>` slab and using `thread_local!` (while Kestrel is single-threaded) is a small, localized change — **not** a rewrite.
- **`String::clone()` on every `str_eq` and `concat` read** — [`crates/runtime/src/lib.rs`](../crates/runtime/src/lib.rs)  
  `get_str()` clones the entire `String` just to compare or concatenate. Borrowing `&str` inside a single `with_store` closure eliminates two unnecessary heap allocations per `concat`/`str_eq`.
- **Single-file compilation & no module system** — [`crates/cli/src/main.rs`](../crates/cli/src/main.rs)  
  Everything must live in one `.ks` file. Fine for M2; needed before real apps.
- **`kestrel build` shells out to `rustc` on every build** — [`crates/cli/src/main.rs:365-395`](../crates/cli/src/main.rs)  
  Adds ~1s overhead per build and requires a full Rust toolchain at runtime.
- **Zero unit tests inside `crates/codegen`** — `crates/codegen` is currently tested only via `crates/cli/tests/e2e.rs`. A fast Cranelift IR/verification test in `codegen` would catch ABI bugs quickly without linking.
- **OOB/div-zero trap calls exit without unwinding** — [`crates/runtime/src/lib.rs`](../crates/runtime/src/lib.rs)  
  `std::process::exit(1)` is clean and safe for CLI programs; OS reclaims process memory. (In-process unit tests cannot call the C ABI `kestrel_rt_panic_*` functions directly without terminating the test runner.)

---

## 2. Limits of Our Reference Counting

Our unified `Store` + iterative release (`Vec<i64>` work stack) is genuinely solid for **acyclic** graphs: deterministic freeing, zero stack overflow at 100,000 depth, safe self-assignment (`a = a`, `a[0] = a[0]`), and zero leaks verified by `KESTREL_CHECK_LEAKS=1`.

Its real limits:

1. **Reference cycles leak forever.**  
   Any cycle reachable through an array (e.g. `struct Node { children: [Node] }` where a parent is pushed into its own descendant's `children`, or `let a: [[int]] = ...` via structs) keeps `refs >= 1` permanently. `say()` detects cycles and prints `<cycle>`, and `release()` never hangs, **but memory is never reclaimed**.
2. **Single-threaded runtime (`thread_local! RefCell<Store>`).**  
   Since Task 3, the runtime store lives in a `thread_local!` `RefCell<Store>` (no mutex overhead, and each unit test thread is isolated). Kestrel programs are currently **single-threaded**. If threads/concurrency are added later, plain `refs: i64` under `RefCell` will need atomic refcounts or per-thread heaps with explicit cross-thread message passing.
3. **Slot-handle indirection overhead.**  
   Handles are `i64` keys in a `HashMap`, so arrays of structs / strings pay hash lookup + mutex lock + retain/release on every element access.
4. **No cycle leak test in E2E yet.**  
   We test iterative release and `say()` cycle formatting, and verify zero leaks for *acyclic* programs, but have not documented/tested the exact behavior of `KESTREL_CHECK_LEAKS=1` on a deliberate cycle (it would rightly report exit code `2`).
5. **No allocator/ABI escape hatch.**  
   If a compiled program ever stores a raw handle in an external C library or callback (future milestone), manual retain/release rules will be needed at the boundary.
6. **Handle table fragmentation / memory high-water mark.**  
   The `free` list reuses handle IDs, so long-lived churn won't overflow `i64`, **but** `HashMap` capacity never shrinks back down after a huge temporary spike.

---

## 3. Benchmarks (Compiled `.exe` Only)

Measured on this machine (`x86_64-pc-windows-gnu`, `rustc 1.100.1`, Cranelift `0.139.1`, `KESTREL_CHECK_LEAKS=1`, debug `cli.exe` calling Cranelift default opts + `rustc -O` shim).  
3 runs per binary. Run 1 of each brand-new `.exe` is consistently ~1.2–1.5s due to Windows Defender scanning newly created executables; **runs 2 & 3 reflect actual runtime performance**.

| Benchmark | What it measures | Build time | Run 1 (cold/AV) | Run 2 | Run 3 | Steady avg | Output (verified) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `bench_loop` | 10,000,000 `while` iterations, `sum = sum + 1` | 1,047 ms | 1,244.0 ms | **27.9 ms** | **26.5 ms** | **27.2 ms** | `10000000` |
| `bench_fib30` | Recursive `fib(30)` (~2.69M calls) | 1,098 ms | 1,448.7 ms | **31.6 ms** | **26.9 ms** | **29.3 ms** | `832040` |
| `bench_array` | `push` 200,000 ints + `for-in` sum | 1,056 ms | 1,512.4 ms | **652.1 ms** | **665.2 ms** | **658.7 ms** | `200000, 19999900000` |
| `bench_strings` | 200,000 dead `"hello" + suffix` concats in a loop | 1,152 ms | 1,477.0 ms | **746.1 ms** | **829.3 ms** | **787.7 ms** | `200000` |

### Takeaways

- **Pure native code is fast**: 10M loop iterations in **27 ms** (~370M iterations/sec) and `fib(30)` (~2.69M calls) in **29 ms** (~92M calls/sec).
- **Runtime-managed heap ops are the bottleneck**: `bench_array` (200k `push` + 200k `get`) takes **659 ms** (~3.3 µs per push+get pair), and `bench_strings` (200k concats + frees) takes **788 ms** (~3.9 µs per concat+free). Both are dominated by `Mutex<Store>` locking, `HashMap` hashing, and (for strings) cloning both input `String`s.
- **Peak memory measurement note**: PowerShell 5.1's `Process.PeakWorkingSet64` reported `0 MB` after `WaitForExit()` returned; we did not fabricate a number. A reliable Windows measurement should query `GetProcessMemoryInfo` in the shim before exit (trivial follow-up).
- **Zero leaks confirmed**: all 4 benchmarks ran with `KESTREL_CHECK_LEAKS=1` and exited `0`.

---

## 4. Building on a PC Without This Dev Setup

Right now, another Windows user cloning this repo needs:

1. **Rust toolchain (`rustup` + `cargo` + `rustc`)** — required both to build Kestrel *and* at runtime when running `kestrel build` / `kestrel run` (because `link_exe()` invokes `rustc`).
2. **Matching Windows target toolchain**:
   - Currently [`crates/cli/src/main.rs`](../crates/cli/src/main.rs) hardcodes `-lmingwex` and `-lmsvcrt`, so **only `x86_64-pc-windows-gnu` works out of the box** (requires MinGW-w64 / MSYS2 / `rustup toolchain install stable-x86_64-pc-windows-gnu`).
   - On standard `x86_64-pc-windows-msvc`, `link_exe()` will fail unless those flags are gated by `#[cfg(target_env = "gnu")]`.
3. **Internet access on first build** — to download Cranelift (`0.139.1`), `logos`, and `clap` from crates.io (unless vendored).
4. **No external LLVM needed** — Cranelift is pure Rust, which is a huge portability win!

### What would be needed for zero-dev-setup distribution later

- Bundle a prebuilt `kestrel.exe` + `kestrel_runtime.lib`/`libkestrel_runtime.a` + a standalone linker (e.g. `lld-link` or platform system linker) so users don't need `rustc` installed.
- Gate `-lmingwex` / `-lmsvcrt` on `target_env = "gnu"` and test on `x86_64-pc-windows-msvc` CI.

---

## 5. Next 5 Priority Tasks

Ordered by impact per line of code (no rewrites):

| # | Task | Why | Crates | How to test |
| --- | --- | --- | --- | --- |
| **1** | **Fix the 3 real correctness bugs**: (a) `float %` emitting `fdiv`, (b) `StmtKind::Return` passing expected return type (`-> [string]` / `-> [Point]` with `return []`), (c) duplicate function / duplicate param name errors + missing-return check. | All 3 are silent miscompilations today (wrong math, wrong `elem_kind` leak/format on empty array return, invalid handle `0` when falling off a non-void function). | `types`, `ir`, `codegen` | Add unit tests in `types` (dup fn/param, missing return, float `%` if rejected) + E2E test for `fun empty() -> [string] { return [] }` with `KESTREL_CHECK_LEAKS=1` + float `%` E2E test. |
| **2** | **Gate linker flags for both `windows-gnu` and `windows-msvc`** (and fix `README`/`AGENTS` wording). | Hardcoding `-lmingwex`/`-lmsvcrt` breaks builds on the default Windows Rust toolchain (`msvc`). | `cli` | `cargo test --all` on `windows-gnu` AND verify `#[cfg(target_env = "msvc")]` link args in a dry-run / CI matrix. |
| **3** | **Replace `Mutex<HashMap<i64, Entry>>` with a `thread_local!` `Vec<Option<Entry>>` slab & borrow `&str` in `concat`/`str_eq`.** | Biggest single perf win (~5–10× faster arrays and strings) in ~80 lines without changing the IR, ownership model, or C ABI. | `runtime` | Re-run `bench_array` and `bench_strings` and compare steady-state ms (target: well under 150 ms). Keep 100k-deep chain and `KESTREL_CHECK_LEAKS=1` passing. |
| **4** | **Key `known_strings` by slot ID + add `else if`, `break`, `continue`.** | Eliminates the shadowing edge case in `ir` and makes real loop/branch programs much cleaner to write. | `parser`, `types`, `ir`, `codegen` | Parser/types/IR tests for shadowing, `else if`, `break`/`continue` inside `while`/`for-in` (especially verifying `ReleaseVar` runs on `break`/`continue` with `KESTREL_CHECK_LEAKS=1`!). |
| **5** | **Measure peak memory inside the shim + add a lightweight `codegen` verification test + CI workflow.** | Gives real peak-memory numbers (fixing the `0 MB` PowerShell gap), catches Cranelift verifier bugs fast, and keeps `windows-gnu` + `windows-msvc` green on every push. | `cli`, `codegen`, `.github/workflows` | Confirm `bench_strings` reports stable non-zero peak MB across 10k vs 1M iterations; run `fmt`, `clippy`, `test` in CI. |

---

*End of review. Stopped without writing compiler code.*
