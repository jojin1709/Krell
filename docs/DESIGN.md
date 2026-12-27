# Kestrel Design Notes (Milestone 1, crates: ir, codegen, runtime, cli)

This document records the design decisions for the remaining crates. It is a
working document; the code in those crates must match it.

## Shared representation

- The IR is a linear instruction list (a stack machine). Each instruction
  consumes operands from a value stack and produces results.
- Values are untyped `i64` stack slots. Their static types were already
  established by the type checker, so no runtime type checks are needed.
- Strings are interned: the IR carries `PushStr(usize)` where the `usize`
  indexes a global string table (built during IR construction).
- Variables are slots: `GetVar(i)` pushes the variable's current value;
  `SetVar(i)` stores the top of the stack into variable slot `i`.

## IR instruction set

```rust
pub enum Instr {
    PushInt(i64),
    PushFloat(f64),
    PushBool(bool),
    PushStr(usize),
    BinOp(BinOp),      // pops 2 (rhs, lhs), pushes 1
    Concat,            // pops 2 string values, pushes 1 (concatenated string)
    Neg,               // pops 1, pushes 1
    Not,               // pops 1 (bool), pushes 1
    Call { func: String, nargs: usize }, // args are on the stack; pushes 1 (0 for void)
    Jump(usize),       // unconditional jump to instruction index
    JumpIfFalse(usize), // pops condition (bool), jumps if false
    SetVar(usize),     // pops 1, stores into var slot
    GetVar(usize),     // pushes var slot value
}
```

`Concat` is emitted only when the two operands are not statically known
string values; when they are known (see below) the IR folds the
concatenation into a new interned string.

## IR construction (crates/ir)

`lower(program) -> Result<Program, String>` where `Program` contains a
`string_table: Vec<String>` and `functions: Vec<FunctionInstr>` each with
`params: Vec<usize>` (var slots for parameters) and `instrs: Vec<Instr>`.

Construction rules:
- Walk statements in order; maintain `env: HashMap<String, usize>` mapping
  variable names to var slots, and `known: HashMap<String, Option<usize>>`
  mapping variable names to their known string value (index) when the
  value is a compile-time-known string; otherwise `None`.
- `let x = e` / `var x = e`: emit code for `e` (leaving one value on the
  stack), then `SetVar(slot(x))`. Infer the slot from a counter.
- Assignment `x = e`: emit code for `e`, then `SetVar(slot(x))`.
- Expression statement: emit code for the expression (discard result).
- `if (c) A else B`: emit cond code, `JumpIfFalse(else_label)`,
  code(A), `Jump(end)`, `else_label:`, code(B), `end:`.
- `while (c) B`: `start:`, code(c), `JumpIfFalse(end)`, code(B),
  `Jump(start)`, `end:`.
- Binary/unary operator expressions: emit operand code(s) in order, then
  the operator instruction. For `+` on two string values that are both
  known, fold to a new interned string (push `PushStr(new_index)`) and do
  not emit `Concat`.
- Function calls: emit argument code(s), then `Call { func, nargs }`.
- String literals: intern them into the string table; `PushStr(index)`.

The IR crate will also provide a small interpreter used by tests to verify
the instruction semantics (stack effects, jumps, SetVar/GetVar).

## Runtime (crates/runtime)

The runtime is a Rust staticlib exposing extern "C" functions with
i64-based signatures (one i64 in, one i64 out unless noted):

- `kestrel_rt_new_int(i64) -> i64`
- `kestrel_rt_new_float(i64) -> i64`   (f64 bits passed as i64)
- `kestrel_rt_new_bool(i64) -> i64`
- `kestrel_rt_new_string(i64, i64) -> i64`  (ptr, len)
- `kestrel_rt_concat(i64, i64) -> i64`  (string index, string index -> new string index)
- `kestrel_rt_binop(i64, i64, i64) -> i64` (op code, lhs, rhs) where op
  codes: 0 add, 1 sub, 2 mul, 3 div, 4 rem, 5 eq, 6 ne, 7 lt, 8 le, 9 gt, 10 ge
- `kestrel_rt_neg(i64) -> i64`
- `kestrel_rt_not(i64) -> i64`
- `kestrel_rt_say(i64) -> ()`  (print the value's representation)

Value model: the runtime keeps a table of boxed values tagged Int/Float/
Bool/Str. `say` prints ints/floats/bools/strings.

Because string constants need their bytes in the final exe, the codegen
crate will embed every string from the IR string table as a data symbol in
the emitted object (use the cranelift ObjectModule data API: declare_data +
define_data with DataDescription). The codegen will then reference those
data symbols when it needs the address of a string to call
`kestrel_rt_new_string`.

## Codegen (crates/codegen)

Use the `cranelift` / `cranelift_object` crates. High-level approach:
- Build an `ObjectModule` via `ObjectBuilder::new(isa, name, libcall_names)`.
- Declare one exported Cranelift function per Kestrel function (symbol =
  the function name; signature = params (i64 each) + one return i64 for
  functions with a return type, zero returns for void functions).
- Walk each function's IR, emitting Cranelift instructions:
  - `PushInt` -> call `kestrel_rt_new_int` (or iconst for constants? runtime call is simpler and uniform)
  - `BinOp` -> call `kestrel_rt_binop` with (op, lhs, rhs)
  - `Call` -> call the callee's Cranelift function with the arg values
  - `Jump`/`JumpIfFalse` -> `br`/`br_if` with block indices
  - `SetVar`/`GetVar` -> local variable slots (cranelift `local.get/set`)
  - `Concat` -> call `kestrel_rt_concat`
- The entry point: the CLI links the object with the runtime staticlib and
  MSVC link.exe; the generated object exports `main` (C main calling the
  `main` Kestrel function? or the codegen exports a function named
  `main` that runs the main function's body). Simplest: codegen emits a
  Cranelift function named `main` (System V calling convention; on Windows
  the COFF symbol is `main`) whose body is the lowered IR of the Kestrel
  `main` function. Then link with the runtime staticlib and MSVC link.exe.

## CLI (crates/cli)

clap-based. Commands: new, check, build, run.
- new: create a project directory with the standard hello.ks.
- check: lex -> parse -> type check; prints ariadne-formatted errors
  (file, line, caret, plain-English reason, suggested fix) unless
  `--json`, then machine-readable JSON.
- build: compile to object via codegen crate, link with link.exe
  (found next to cl.exe or via env KESTREL_VS_MSVC) plus runtime
  staticlib; output `<name>.exe`.
- run: build (or reuse) then execute the exe.

## Error format

Every diagnostic gets: `file.ks:LINE:COL  message`, a caret line, the plain
English reason and a suggested fix. `--json` emits
`{"file":..., "line":..., "col":..., "message":..., "help":...}`.

## Public API contracts (to be implemented exactly)

### crates/ir

```rust
pub enum Instr {
    PushInt(i64),
    PushFloat(f64),
    PushBool(bool),
    PushStr(usize),
    BinOp(BinOp),
    Concat,
    Neg,
    Not,
    Call { func: String, nargs: usize },
    Jump(usize),
    JumpIfFalse(usize),
    SetVar(usize),
    GetVar(usize),
}

pub struct FunctionInstr {
    pub name: String,
    pub params: Vec<usize>,
    pub instrs: Vec<Instr>,
}

pub struct Program {
    pub string_table: Vec<String>,
    pub functions: Vec<FunctionInstr>,
}

pub fn lower(program: &parser::Program) -> Result<Program, String>
```

`BinOp` is `parser::BinOp`.

### crates/codegen

```rust
pub fn generate(program: &ir::Program) -> Result<Vec<u8>, String>
```
`generate` returns the raw bytes of a COFF object file (x86_64-pc-windows-msvc).

### crates/runtime

Rust staticlib (crate-type = ["staticlib"]) exposing `#[no_mangle] pub extern "C"` functions (see "Runtime" above):

- kestrel_rt_new_int(i64) -> i64
- kestrel_rt_new_float(i64) -> i64
- kestrel_rt_new_bool(i64) -> i64
- kestrel_rt_new_string(i64, i64) -> i64
- kestrel_rt_concat(i64, i64) -> i64
- kestrel_rt_binop(i64, i64, i64) -> i64
- kestrel_rt_neg(i64) -> i64
- kestrel_rt_not(i64) -> i64
- kestrel_rt_say(i64)

### crates/cli

`kestrel <command> [args]` via clap:
- `new <name>` — scaffold a project directory with the standard hello.ks.
- `check [--json] <file>` — lex, parse, type check; pretty errors (ariadne)
  or JSON.
- `build <file>` — run the pipeline, emit the object, link with MSVC
  link.exe plus the runtime staticlib; produce `<file-stem>.exe`.
- `run <file>` — build if needed, then execute the exe.

The cli needs the objects/files paths; it can locate the runtime staticlib
via `cargo metadata` or by searching `target\release` for
`libruntime.a`.
