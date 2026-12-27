# Kestrel — Milestone 1 Plan

Goal: `kestrel run examples/hello.ks` compiles to a native exe and runs it.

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

## Milestones

### Milestone 1 — pipeline + hello world

- [ ] Toolchain ready: cargo/rustc on PATH; MSVC Build Tools (cl.exe/link.exe).
- [ ] Workspace `E:\project\kestrel` with crates: logos(lexer), parser, types, ir, codegen, runtime, cli.
- [ ] lexer: tokens, positions, comments, string escapes.
- [ ] parser: recursive descent + Pratt expression parsing; AST.
- [ ] types: own type checker (int/float/bool/string, let/var, if/else, while, functions, inference).
- [x] ir: simple linear IR (stack-based opcodes).
- [gen] codegen: Cranelift (cranelift-object) → object file; link with MSVC link.exe.
- [x] runtime: print/say builtin implemented in a small Rust runtime library.
- [x] cli: clap-based `new`, `check`, `build`, `run`; friendly error rendering (+ JSON).
- [x] examples/hello.ks; `kestrel run examples/hello.ks` prints "Hello, Jojin" and 5.

## Later (only on request)

Memory management design beyond basics, Resource Contracts, stdlib,
web, AI agents, mobile, self-hosting; website/playground UI (Apple-style,
flat, spacious).

## Progress log

- 2026-12-26: rule 1 done (cargo on PATH; MSVC Build Tools installed).
- 2026-12-26: spec/grammar.md and this plan written.
- 2026-12-26: lexer (logos) and parser implemented with tests.
- 2026-12-26: type checker implemented with tests.
- 2026-12-26: design notes for ir/codegen/runtime/cli written in docs/DESIGN.md.
