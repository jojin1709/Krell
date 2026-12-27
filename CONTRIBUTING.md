# Contributing to Kestrel

Thank you for your interest in contributing to Kestrel!

## Development Setup

- Rust toolchain (`cargo` / `rustc`, stable)
- Windows `x86_64` (MSVC or GNU toolchain; CI runs on `windows-latest` MSVC)

## Before Submitting a Pull Request

Please make sure all checks pass locally:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all
```

Run the examples with leak checking enabled:

```powershell
$env:KESTREL_CHECK_LEAKS = "1"
cargo run -p cli -- run examples/hello.ks
cargo run -p cli -- run examples/structs.ks
cargo run -p cli -- run examples/arrays.ks
```

## Guidelines

1. Keep changes small, focused, and in the dependency build order: `lexer` → `parser` → `types` → `ir` → `codegen` → `runtime` → `cli`.
2. Do not use `unwrap()` on user input; the compiler must never panic on invalid `.ks` code.
3. Errors should include file, line, column, caret, plain-English message, and a suggested fix.
4. Add tests for every bug fix (failing first when possible) and every new feature.
5. Respect `NO_COLOR` in CLI output.

## Licensing

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Kestrel shall be dual-licensed under **MIT** and **Apache-2.0** (see [LICENSE](LICENSE)).
