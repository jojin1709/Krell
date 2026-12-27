# KESTREL

Kestrel is a beginner-friendly, fast, memory-safe language for web, apps, AI agents and native software.

Status: **Milestone 1** — the compiler pipeline (lexer, parser, type checker, IR, Cranelift codegen, CLI) is under construction. See `spec/grammar.md` for the language grammar and `docs/PLAN.md` for the build plan.

## Commands (once built)

- `kestrel new <name>`
- `kestrel check <file>`
- `kestrel build <file>`
- `kestrel run <file>`

Milestone 1 acceptance: `kestrel run examples/hello.ks` compiles to a native exe and runs it (prints `Hello, Jojin` and `5`).
