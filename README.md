<h1 align="center">Kestrel</h1>

<p align="center"><em>A beginner-friendly, fast, memory-safe programming language that compiles to native code.</em></p>

<p align="center"><em>Written in pure Rust with a Cranelift backend — no VM, no garbage collector, no semicolons.</em></p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust-orange?style=flat-square&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/Backend-Cranelift-30363d?style=flat-square" alt="Cranelift">
  <img src="https://img.shields.io/badge/Platform-Windows%20x86__64-0078D6?style=flat-square&logo=windows&logoColor=white" alt="Windows x86_64">
  <img src="https://img.shields.io/badge/Status-Milestone%201%20Complete-238636?style=flat-square" alt="Status">
  <br>
  <a href="https://github.com/jojin1709/kestrel"><img src="https://img.shields.io/github/stars/jojin1709/kestrel?style=social" alt="GitHub stars"></a>
  <a href="https://github.com/sponsors/jojin1709"><img src="https://img.shields.io/github/sponsors/jojin1709?style=social&label=Sponsor" alt="GitHub Sponsors"></a>
</p>

<p align="center">Pure Rust + Cranelift · Native executables · Explicit refcounting (no GC) · Friendly errors with carets</p>

<p align="center">
  <a href="spec/grammar.md">Language Spec</a> ·
  <a href="docs/PLAN.md">Build Plan</a> ·
  <a href="docs/DESIGN.md">Design Notes</a> ·
  <a href="examples/hello.ks">Hello Example</a> ·
  <a href="https://github.com/jojin1709/kestrel/issues">Issues</a>
</p>

<p align="center">Made in India 🇮🇳 by <a href="https://github.com/jojin1709">JOJIN JOHN</a> · <a href="https://github.com/sponsors/jojin1709">❤️ Sponsor me</a> · <a href="https://www.linkedin.com/in/jojin-john/">LinkedIn</a></p>

---

## Why Kestrel

- **Clean, Readable Syntax** — Small keyword surface, type inference for `let`/`var`, no semicolons, and clear `if`/`else`/`while` control flow.
- **Native Speed via Cranelift** — Compiles straight to native `x86_64` COFF object code and links a standalone `.exe` — no interpreter or VM overhead.
- **No Garbage Collector** — `int`, `float`, and `bool` are native Cranelift values (`i64`/`f64`/`i64`). Heap values (`string` in M1; `struct` and `[T]` in M2) use explicit reference counting with deterministic release.
- **Compiler Never Panics** — Errors report file, line, column, caret, plain-English explanation, and a suggested fix. Supports `NO_COLOR` and `--json` for editor/tooling integration.
- **Simple, Modular Workspace** — Seven focused Rust crates (`lexer` → `parser` → `types` → `ir` → `codegen` → `runtime` → `cli`).

---

## Example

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

Output:

```text
Hello, Jojin
5
```

---

## Quick Start

> **Requirements:** Rust toolchain (`cargo` / `rustc`) and MSVC Build Tools on Windows (`x86_64`).

```powershell
# Run the test suite
cargo test --all

# Check the example (pretty diagnostics, or pass --json)
cargo run -p cli -- check examples/hello.ks

# Compile and run examples/hello.ks as a native executable
cargo run -p cli -- run examples/hello.ks
```

### CLI Commands

| Command | Description |
| --- | --- |
| `kestrel new <name>` | Create a new project folder with a starter `hello.ks` file. |
| `kestrel check [--json] <file>` | Lex, parse, and type-check a file without emitting an executable. |
| `kestrel build <file>` | Compile to native object code and link `<name>.exe` with the runtime. |
| `kestrel run <file>` | Build and execute the resulting native executable. |

---

## Milestones

| Milestone | Scope | Status |
| --- | --- | --- |
| **Milestone 1** | Pipeline + `hello.ks`: `int`, `float`, `bool`, `string`, `let`/`var`, block scoping, `if`/`else`, `while`, functions, `say()`, refcounted strings, CLI, E2E tests. | **Done** |
| **Milestone 2** | Structs & arrays: struct defs/literals/field access, array literals/indexing/`len`/`push`, `for-in` loops, iterative refcount release, cycle-safe `say()`, checked out-of-bounds & divide-by-zero runtime errors. | **In progress** (`lexer` done; `parser` → `cli` next) |
| **Later** | Cycle collection / weak refs, Resource Contracts, stdlib, web, AI agents, mobile, self-hosting. | Planned |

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
| [`crates/parser`](crates/parser) | Recursive-descent + Pratt expression parser producing a spanned AST without panicking. |
| [`crates/types`](crates/types) | Type checker with lexical block scoping, inference, function checks, and spanned diagnostics. |
| [`crates/ir`](crates/ir) | Linear stack-machine IR with compile-time string concatenation folding. |
| [`crates/codegen`](crates/codegen) | Cranelift (`cranelift-object`) lowering to Windows `x86_64` COFF object exporting `kestrel_entry`. |
| [`crates/runtime`](crates/runtime) | Rust `staticlib` providing refcounted heap storage, string ops, and `say_*` builtins. |
| [`crates/cli`](crates/cli) | `clap` CLI (`new`, `check [--json]`, `build`, `run`), pretty error formatter (`NO_COLOR`), and linker shim. |

---

## Documentation

- [`spec/grammar.md`](spec/grammar.md) — Lexical structure, EBNF grammar, semantics, ownership model, and runtime error rules.
- [`docs/PLAN.md`](docs/PLAN.md) — Milestone breakdown and crate-by-crate checklist.
- [`docs/DESIGN.md`](docs/DESIGN.md) — Value representation, ownership invariants, and crate contracts.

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
