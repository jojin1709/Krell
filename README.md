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
  <img src="https://img.shields.io/badge/Status-Milestone%203%20Complete-238636?style=flat-square" alt="Status">
  <a href="https://github.com/jojin1709/kestrel/actions/workflows/ci.yml"><img src="https://github.com/jojin1709/kestrel/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-30363d?style=flat-square" alt="License"></a>
  <br>
  <a href="https://github.com/jojin1709/kestrel"><img src="https://img.shields.io/github/stars/jojin1709/kestrel?style=social" alt="GitHub stars"></a>
  <a href="https://github.com/sponsors/jojin1709"><img src="https://img.shields.io/github/sponsors/jojin1709?style=social&label=Sponsor" alt="GitHub Sponsors"></a>
</p>

<p align="center">Pure Rust + Cranelift · Native executables · Structs, arrays &amp; maps · Explicit errors · Modules · No GC</p>

<p align="center">
  <a href="spec/grammar.md">Language Spec</a> ·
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
- **Native Speed via Cranelift** — Compiles straight to native `x86_64` COFF object code and links a standalone `.exe` — no interpreter or VM overhead.
- **No Garbage Collector** — `int`, `float`, and `bool` are native Cranelift values (`i64`/`f64`/`i64`). Heap values (`string`, `struct`, `[T]`, `map[K, V]`) live in a single `thread_local!` reference-counted slab `Store` with **iterative** release (safe at 100,000+ depth).
- **Safe Runtime Errors** — Array out-of-bounds, `pop()` on empty array, `remove_at()` out-of-bounds, integer/float divide by zero, integer modulo by zero, and `i64::MIN / -1` print a friendly message with file and line and exit with code `1` — never a crash.
- **Compiler Never Panics** — Compile errors report file, line, column, caret, plain-English explanation, and a suggested fix. Supports `NO_COLOR` and `--json` for tooling.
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

### Structs (`examples/structs.ks`)

```kestrel
struct Point {
    x: int,
    y: int,
    label: string,
}

fun move_point(p: Point, dx: int, dy: int) {
    p.x = p.x + dx
    p.y = p.y + dy
}

fun main() {
    let origin = Point { label: "origin", y: 0, x: 0 }
    let same = origin
    move_point(same, 3, 4)

    say(origin.label)
    say(origin.x)
    say(origin.y)
    say(origin)
}
```

### Arrays & `for-in` (`examples/arrays.ks`)

```kestrel
fun sum_all(xs: [int]) -> int {
    var total = 0
    for x in xs {
        total = total + x
    }
    return total
}

fun main() {
    let nums = [10, 20, 30]
    nums[1] = 25
    push(nums, 40)

    say(len(nums))
    say(nums)
    say(sum_all(nums))

    let names: [string] = []
    push(names, "Ada")
    push(names, "Grace")
    for name in names {
        say(name)
    }
}
```

### Key rules

- `let` vs `var`: `let` prevents **reassigning the variable name** (`x = ...`). Struct and array **contents** (`p.x = ...`, `xs[i] = ...`, `push(xs, ...)`) are mutable through both `let` and `var` bindings, including function parameters.
- **Shared references**: assigning `let b = a` shares the same array or struct (refcounted, not deep-copied).
- **`for-in` snapshot**: `for x in xs { ... }` snapshots the array handle and initial length once, so pushing inside the loop never causes an infinite loop or use-after-free.
- **`say()`**: prints primitives, strings, arrays (`[10, 25, 30, 40]`), and structs (`Point { x: 3, y: 4, label: "origin" }`) using an iterative, cycle-safe formatter (`<cycle>`).

---

## Quick Start

> **Requirements:** Rust toolchain (`cargo` / `rustc`) and MSVC Build Tools on Windows (`x86_64`).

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
| `kestrel build [-o <path>] <file>` | Compile to native object code and link `<name>.exe` (or `<path>`) with the runtime. |
| `kestrel run <file>` | Build and execute the resulting native executable (`KESTREL_CHECK_LEAKS=1` checks zero live heap objects; `KESTREL_REPORT_PEAK_MEM=1` prints peak working set MB). |

---

## Known Limitations

- **Reference cycles**: Kestrel uses pure reference counting with no cycle collector yet. Non-cyclic data is freed immediately when refcounts reach zero; deliberate reference cycles (e.g. via `struct Node { children: [Node] }` pointing back to an ancestor) are not automatically collected until the later memory-management milestone. `say()` detects cycles safely and prints `<cycle>`.
- **Direct struct self-containment**: `struct A { next: A }` (or mutual direct cycles `A -> B -> A`) is a compile error. Use array indirection (`[Node]`).
- **Platform & threading**: currently targets Windows `x86_64` with a single-threaded runtime (`thread_local! RefCell<Store>`).

---

## Milestones

| Milestone | Scope | Status |
| --- | --- | --- |
| **Milestone 1** | Pipeline + `hello.ks`: `int`, `float`, `bool`, `string`, `let`/`var`, block scoping, `if`/`else`, `while`, functions, `say()`, refcounted strings, CLI, E2E tests. | **Done** |
| **Milestone 2** | Structs & arrays: struct defs/literals/field access, array literals/indexing/`len`/`push`, `for-in` loops (snapshotted), `else if`, `break`/`continue`, iterative refcount release, cycle-safe `say()`, checked out-of-bounds & divide-by-zero runtime errors, `thread_local!` slab store, zero-leak E2E checks. | **Done** |
| **Milestone 3** | Explicit error handling (`T !`, `!`, `fail`, `try`, short-circuit `or`, `catch`, zero-alloc `err_out` ABI, `main() -> !`), insertion-ordered maps (`map[K, V]`, `has`/`remove`/`keys`/`len`, fallible `m[k]`), and relative modules/imports (`as` alias, diamond cache, circular import detection). | **Done** |
| **Milestone 4** | Unicode string builtins (`len`, `substr`, `trim`, `split`, `replace`, `parse_int`/`parse_float`), math (`abs`/`min`/`max`/`floor`/`ceil`/`round`/`pow`, `sqrt` returning `NaN` for negatives, `to_float`, fallible `to_int`), file I/O (`read_file`/`write_file`/`append_file`/`file_exists`), keyboard `input()`, and `serde_json` JSON (deep-copy, bounded depth `128`). | **Done** |

---

## Architecture

```mermaid
flowchart LR
    SRC[".ks Source"] --> LEX["lexer (logos)"]
    LEX --> PAR["parser (AST + Spans)"]
    PAR --> TYP["types (Checker)"]
    TYP --> IR["ir (Stack IR)"]
    IR --> CG["codegen (Cranelift)"]
    CG --> EXE["Native .exe"]
    RT["runtime (staticlib)"] --> EXE
    CLI["cli (clap)"] -. "orchestrates" .-> LEX
```

| Crate | Responsibility |
| --- | --- |
| [`crates/lexer`](crates/lexer) | `logos`-based tokenizer with `line`/`col` positions, comments, and string escapes. |
| [`crates/parser`](crates/parser) | Recursive-descent + Pratt expression parser producing a spanned AST with nesting-depth guard (`MAX_DEPTH = 64`). |
| [`crates/types`](crates/types) | Type checker with lexical block scoping, struct cycle detection, fallible error checking, maps, builtins (`say`/`len`/`push`/`has`/`remove`/`keys`), and spanned diagnostics. |
| [`crates/ir`](crates/ir) | Linear stack-machine IR with struct/array/map/error ops, `for-in` snapshot, block/loop-exit cleanup, source lines, and slot-keyed string folding. |
| [`crates/codegen`](crates/codegen) | Cranelift (`cranelift-object`) lowering to Windows `x86_64` COFF object with hidden `err_out` ABI, checked div/mod/overflow, and startup struct metadata. |
| [`crates/runtime`](crates/runtime) | Rust `staticlib` with `thread_local!` refcounted slab `Store`, iterative release, insertion-ordered maps, cycle-safe `say_heap`, and friendly OOB/div-zero errors. |
| [`crates/cli`](crates/cli) | `clap` CLI (`new`, `check [--json]`, `build`, `run`), module loader (`modules.rs`), pretty error formatter (`NO_COLOR`), and linker shim with leak & peak-mem checks. |

---

## Documentation

- [`spec/grammar.md`](spec/grammar.md) — Lexical structure, EBNF grammar, semantics, ownership model, and runtime error rules.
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
