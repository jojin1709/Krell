# Kestrel Design Notes

This document reflects the **current Milestone 1 implementation** and the
approved **Milestone 2 design** (structs and arrays).

## Value representation (current Milestone 1 + Milestone 2)

- **Primitives (`int`, `float`, `bool`)**: native Cranelift values (`i64`, `f64`,
  `i64`). No runtime boxing, no heap allocation, no refcounting.
- **Heap values (`string` in M1; `string`, `struct`, `[T]` in M2)**: `i64`
  handles into the runtime's reference-counted `Store`. Handle `0` is reserved
  as null/empty (`retain(0)` and `release(0)` are no-ops).
- **Ownership**:
  - `let`/`var` controls **reassigning the variable name only** (`x = v`
    requires `var`). Array and struct contents are mutable through both `let`
    and `var` bindings, including function parameters.
  - Producers return owned refs (+1). Reads of heap values retain (+1).
    Stores consume the new value and release the old value (so self-assignment
    `a = a`, `a[0] = a[0]`, `p.x = p.x` is safe).
  - `Pop` releases discarded heap values. `Return`/`ReturnVoid` release all
    live heap local slots (including parameters). M2 also releases block-local
    heap variables at block exit.
  - M2 frees nested objects **iteratively** using an explicit `Vec<i64>` work
    stack (never recursion), so a 100,000-deep chain frees without overflowing
    the stack.

## Crate-by-crate design

### `crates/lexer`
- Uses the `logos` crate for tokenization with manual `/* ... */` block-comment
  handling and `line`/`col` tracking.
- M2 adds keywords `struct`, `for`, `in` and symbols `[`, `]`, `.`.

### `crates/parser`
- Handwritten recursive descent parser with Pratt expression parsing.
- AST carries `Span { line, col }` on expressions and statements. Never panics
  on bad input; returns `Diagnostic`.
- M2 adds `StructDef`, `TypeName::Named`/`Array`, optional `: type` on
  `let`/`var`, `StmtKind::ForIn`, lvalue assignment targets, `StructLit`,
  `ArrayLit`, `Field`, and `Index`.

### `crates/types`
- Walks the AST with lexical block scoping (`scopes: Vec<HashMap<String, Binding>>`).
- Checks bindings, inference, operators, function arity/types, return types,
  and `if`/`while` conditions. All errors carry `Span`.
- M2 adds `Type::Struct(String)` and `Type::Array(Box<Type>)`, struct cycle
  checking (reject direct self-containment `struct A { next: A }` and direct
  cycles without array indirection), homogeneous arrays, `len`/`push` builtins,
  `for-in`, and `say()` accepting structs and arrays.

### `crates/ir`
- Linear stack-machine IR lowered from the AST.
- `Program { string_table, functions }` (M2 adds `source_file` and struct
  layouts).
- `FunctionInstr { name, params, param_types, ret, instrs, nlocals, local_types }`
  (M2 adds parallel `lines: Vec<usize>`).
- Current M1 instructions: `PushInt`, `PushFloat`, `PushBool`, `PushStr`,
  `BinOp`, `Concat`, `Neg`, `Not`, `Call`, `Jump`, `JumpIfFalse`, `SetVar`,
  `GetVar`, `Pop`, `Return`, `ReturnVoid`.
- Folds `+` on compile-time-known strings into a single interned `PushStr`.
- M2 adds struct/array opcodes, `Release`, `for-in` lowering (snapshot array
  handle and initial `len`), and block-exit cleanup.

### `crates/runtime`
- Rust `staticlib` (`libkestrel_runtime.a`) exposing `#[no_mangle] pub extern "C"`
  functions.
- Current M1 exports:
  - `kestrel_rt_new_string(ptr: i64, len: i64) -> i64`
  - `kestrel_rt_str_retain(h: i64)`
  - `kestrel_rt_str_release(h: i64)`
  - `kestrel_rt_concat(a: i64, b: i64) -> i64` (consumes both inputs)
  - `kestrel_rt_str_eq(a: i64, b: i64) -> i64`
  - `kestrel_rt_say_int(v: i64)`
  - `kestrel_rt_say_float(v: f64)`
  - `kestrel_rt_say_bool(v: i64)`
  - `kestrel_rt_say_string(h: i64)`
- M2 unifies `Store` with `HeapObj::{Str, Array, Struct}` and `StructMeta`
  (`name`, `field_names`, `field_kinds: Vec<ValKind>`), iterative release via
  explicit work stack, cycle-safe `say` formatting (`[1, 2, 3]`,
  `Point { x: 1, y: 2 }`, `<cycle>`), array/struct helpers, and friendly
  `panic_div_zero` / `panic_oob` helpers that print `runtime error at <file>:<line>`
  to `stderr` and call `std::process::exit(1)`.

### `crates/codegen`
- Uses `cranelift-codegen`, `cranelift-frontend`, `cranelift-module`, and
  `cranelift-object` to emit a native Windows COFF object (`x86_64`) exporting
  `kestrel_entry`.
- String literals are emitted as local read-only data symbols (`__kstr_<i>`).
- Functions use `CallConv::WindowsFastcall`.
- M2 embeds `__kestrel_src_file`, checks int `/` and `%` (`rhs == 0`,
  `i64::MIN / -1` / `% -1`) and float `/` (`rhs == 0.0`), and lowers struct/array
  opcodes with the retain/release ownership rules above.

### `crates/cli`
- `clap`-based CLI with `new`, `check [--json]`, `build`, `run`.
- Built-in error formatter renders `file:line:col`, source line, caret, plain-English
  reason, and help hint; respects `NO_COLOR`; `--json` emits machine-readable
  JSON diagnostics.
- `build`/`run` links the generated COFF object + `libkestrel_runtime.a` using a
  tiny Rust shim compiled with `rustc` (calling `kestrel_entry`) to produce a
  native `.exe`.
