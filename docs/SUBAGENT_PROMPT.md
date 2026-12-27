You are building the remaining Kestrel compiler crates in the project at E:\project\kestrel (Windows). Work only inside that folder. Rust toolchain: cargo/rustc live in C:\Users\jojin\.cargo\bin; prefix shell commands with `$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH";` (PowerShell) or call the full path. MSVC link.exe is at C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\14.44.35207\bin\Hostx64\x64\link.exe.

First read these files to understand the project and the exact specs:
- E:\project\kestrel\AGENTS.md
- E:\project\kestrel\docs\DESIGN.md
- E:\project\kestrel\docs\PLAN.md
- E:\project\kestrel\spec\grammar.md
- E:\project\kestrel\Cargo.toml and the existing crate sources: crates/lexer/src/lib.rs, crates/parser/src/lib.rs, crates/types/src/lib.rs, crates/parser/tests/parser.rs, crates/types/tests/types.rs, examples/hello.ks
The lexer, parser and type checker are DONE and must keep working: run `cargo test -p logos -p parser -p types` (with the PATH prefix) and make sure they pass. Do not modify their behavior.

Task: implement the four remaining crates exactly per docs/DESIGN.md (read it carefully - it contains the exact public API contracts):

1. crates/ir: implements `lower(program: &parser::Program) -> Result<Program, String>` plus the `Instr`, `FunctionInstr`, `Program` types exactly as specified in the "Public API contracts" section of docs/DESIGN.md.
2. crates/runtime: Rust staticlib (crate-type is already ["staticlib"] in crates/runtime/Cargo.toml) exposing #[no_mangle] pub extern "C" functions: kestrel_rt_new_int(i64)->i64, kestrel_rt_new_float(i64)->i64, kestrel_rt_new_bool(i64)->i64, kestrel_rt_new_string(i64,i64)->i64, kestrel_rt_concat(i64,i64)->i64, kestrel_rt_binop(i64,i64,i64)->i64 (op codes: 0 add,1 sub,2 mul,3 div,4 rem,5 eq,6 ne,7 lt,8 le,9 gt,10 ge), kestrel_rt_neg(i64)->i64, kestrel_rt_not(i64)->i64, kestrel_rt_say(i64).
3. crates/codegen: `pub fn generate(program: &ir::Program) -> Result<Vec<u8>, String>` returning raw bytes of a COFF object (x86_64-pc-windows-msvc), built with cranelift + cranelift-object (versions already declared in crates/codegen/Cargo.toml; fix versions via cargo if they do not resolve). It must emit one Cranelift function per Kestrel function plus a `main` entry, call the runtime externs for value creation/binops/concat/say, and support the IR jumps (Jump/JumpIfFalse). String constants must be embedded as data in the object (use the cranelift ObjectModule data API: declare_data + define_data with DataDescription).
4. crates/cli: clap-based CLI with commands new, check [--json], build, run. Pipeline: read file -> logos::lex -> parser::parse -> types::check -> ir::lower -> codegen::generate -> write object -> link with the MSVC link.exe found at the path above plus the runtime staticlib (find libruntime.a under target\release or via cargo metadata). `run` builds if needed then executes the exe. Error output: ariadne-formatted (file, line, caret, plain-English reason, suggested fix) unless --json (then machine-readable JSON). Respect NO_COLOR; friendly, slightly playful but always clear messages. `new <name>` scaffolds a project dir with the standard hello.ks (same content as examples/hello.ks).

Engineering rules (from AGENTS.md, must hold):
- Never panic on bad input; no unwrap() on user input; no stubs/TODOs presented as done.
- After each crate: cargo fmt, cargo clippy, cargo test; fix everything.
- Add tests for correct and broken programs in each crate (tests/ directories or unit tests).
- The milestone acceptance: `kestrel run examples/hello.ks` compiles to a native exe and runs it, printing "Hello, Jojin" then "5".
- Update AGENTS.md progress at the end.

Start with crates/ir (it only depends on logos/parser/types), test it, then runtime, then codegen, then cli. If the Cranelift API details are unclear, consult https://docs.rs (cranelift, cranelift-object, cranelift-module).

Report back: a summary of what was implemented per crate, the test/fmt/clippy results, and any deviations from docs/DESIGN.md with reasons.
