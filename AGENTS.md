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

## Progress

- 2026-12-26: rule 1 done (cargo on PATH; MSVC Build Tools installed).
- 2026-12-26: `spec/grammar.md` and `docs/PLAN.md` written.
- 2026-12-26: workspace skeleton created (crates: logos, parser, types, ir, codegen, runtime, cli).
- 2026-12-26: `examples/hello.ks` created.
- 2026-12-26: lexer (`logos`) implemented with tests.
- 2026-12-26: parser implemented with tests (incl. precedence, statements, broken programs).
- 2026-12-26: type checker implemented with tests.
- 2026-12-26: design notes for ir/codegen/runtime/cli written in `docs/DESIGN.md`.
