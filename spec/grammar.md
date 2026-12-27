# Kestrel Language Specification (Milestone 1 + Milestone 2 Design)

Status:
- **Milestone 1** — implemented (lexer, parser, type checker, IR, Cranelift codegen, refcounted string runtime, CLI `new`/`check`/`build`/`run`).
- **Milestone 2** — **Design only (awaiting approval)** — structs and arrays only.

## 1. Design goals

- Beginner-friendly: small keyword surface, readable names, no semicolons.
- Fast: tree-walking-free pipeline, native code via Cranelift.
- Memory-safe: the compiler must never panic on bad input; all compile errors
  are reported with file, line, caret and a suggested fix. Runtime errors
  (out-of-bounds, divide by zero) print a friendly message with file and line
  and exit cleanly — never a crash.
- Explicit over inference-heavy: `let` is immutable, `var` is mutable.

## 2. Lexical structure

| Element | Syntax |
|---|---|
| Comments | `//` to end of line; `/* ... */` (no nesting) |
| Identifier | `[A-Za-z_][A-Za-z0-9_]*` |
| Keywords | `fun`, `let`, `var`, `if`, `else`, `while`, `return` |
| M2 Keywords | `struct`, `for`, `in` |
| Control Keywords | `break`, `continue` |
| Type names | `int`, `float`, `bool`, `string` (also keywords in type position) |
| Integer literal | `[0-9]+` |
| Float literal | `[0-9]+ '.' [0-9]+` |
| String literal | `"..."` with escapes `\"`, `\\`, `\n`, `\t`, `\r` |
| Symbols | `( ) { } , : = -> == != <= >= < > + - * / % !` |
| M2 Symbols | `[ ] .` |

No semicolons anywhere. Statements are separated by whitespace/newlines.

## 3. Grammar (EBNF)

```ebnf
program        := top-level*
top-level      := function | struct_def

struct_def     := "struct" IDENT "{" [ struct_field ("," struct_field)* ","? ] "}"
struct_field   := IDENT ":" type

function       := "fun" IDENT "(" [ param ("," param)* ] ")"
                  [ "->" type ]
                  block

param          := IDENT ":" type

block          := "{" { statement } "}"

statement      := "let" IDENT [ ":" type ] "=" expr
                | "var" IDENT [ ":" type ] "=" expr
                | "if" "(" expr ")" block [ "else" ( "if" ... | block ) ]
                | "while" "(" expr ")" block
                | "for" IDENT "in" expr block
                | "break"
                | "continue"
                | "return" [ expr ]
                | lvalue "=" expr
                | expr                       // expression statement

lvalue         := IDENT ( "." IDENT | "[" expr "]" )*

type           := "int" | "float" | "bool" | "string"
                | IDENT                      // declared struct type
                | "[" type "]"               // array type

expr           := comparison
comparison     := additive ( ("==" | "!=" | "<" | "<=" | ">" | ">=") additive )?
additive       := multiplicative ( ("+" | "-") multiplicative )*
multiplicative := unary ( ("*" | "/" | "%") unary )*
unary          := ("-" | "!") unary | postfix
postfix        := primary ( "(" [ expr ("," expr)* ] ")"
                          | "." IDENT
                          | "[" expr "]" )*
primary        := INT | FLOAT | STRING | "true" | "false"
                | struct_lit
                | array_lit
                | IDENT
                | "(" expr ")"

struct_lit     := IDENT "{" [ field_init ("," field_init)* ","? ] "}"
field_init     := IDENT ":" expr

array_lit      := "[" [ expr ("," expr)* ","? ] "]"
```

Notes on grammar disambiguation:
- `if (...)` and `while (...)` always parenthesize their condition, so `IDENT "{"`
  in expression position is unambiguously a `struct_lit`.
- `for IDENT in expr block`: the `expr` is parsed before `{`. If a struct literal
  is ever needed directly as the `for-in` iterable, it is not valid (arrays only).
- Postfix chaining (`a[0].x`, `p.items[i]`, `m[i][j]`) is left-associative.
- `lvalue "=" expr`: parsed only as a statement. If the left-hand side of `=` is
  not a valid assignable target (e.g. a function call result or literal), the
  parser/type checker reports a friendly diagnostic.

`+` is overloaded: string `+` string concatenates; int/float `+` same kind
adds; mixed kinds are a type error. Comparison `< <= > >=` require both
sides to be int/float (`==`/`!=` also work for `bool` and `string`).

## 4. Semantics

### Bindings & scoping
- `let x = e` / `let x: T = e` — immutable binding. Type is inferred from `e`
  (or checked against `T`).
- `var x = e` / `var x: T = e` — mutable binding; `x = e2` may re-assign a value
  of the same type.
- Block scoping is enforced: variables declared inside `{ ... }` (including `if`,
  `else`, `while`, and `for` bodies) cannot be used outside that block.
- `let`/`var` only controls **reassigning the variable name itself** (`x = v`
  requires `var`). Array and struct **contents** are always mutable through
  both `let` and `var` bindings, including function parameters (so `p.x = v`,
  `xs[i] = v`, and `push(xs, v)` are all allowed on `let` bindings and
  parameters).

### Functions
- Parameters are typed; arguments must match exactly (int with int, `[int]` with
  `[int]`, `Point` with `Point`, etc.).
- Return type annotation optional. If omitted, the return type is inferred
  from the `return` expressions; all `return` expressions must agree.
- A function with no `return` statement is a procedure; it may not be used
  in an expression.
- `return` with no expression is only allowed for procedures.
- The special function `main()` is the entry point; `run` compiles and
  invokes it.

### Structs (Milestone 2)
- Defined at top level with `struct Name { field1: Type1, field2: Type2 }`.
- Duplicate struct names or duplicate field names are compile errors.
- Field types must exist (primitive, `[T]`, or a declared struct).
- A struct that **directly** contains itself (e.g. `struct A { next: A }`, or a
  direct cycle like `struct A { b: B }`, `struct B { a: A }`) is a compile error.
  Indirect recursion through an array (e.g. `struct Node { children: [Node] }`)
  is allowed.
- Construction uses named fields: `Point { x: 1, y: 2 }`.
  - Fields may be written in any order.
  - Every field must be provided exactly once (no missing, duplicate, or unknown
    fields).
  - Each initializer expression must match its field's declared type.
- Field read: `p.x` evaluates to the field's declared type.
- Field write: `p.x = expr` checks that `expr` matches the field's declared type.
  Allowed on both `let` and `var` bindings (and function parameters).
- Chained field/index access works: `team.members[0].name = "Ada"`.

### Arrays (Milestone 2)
- Type syntax: `[T]` where `T` is any valid type (including nested `[[int]]`,
  `[string]`, `[Point]`).
- Non-empty array literal: `[e1, e2, ...]`. Element type `T` is inferred from
  the first element; all subsequent elements must have type `T`.
- Empty array literal: `[]`. Requires an expected type from a type annotation
  (`var xs: [int] = []`), function parameter, return type, struct field, or
  assignment target. If no type is known, the compiler reports an error
  suggesting adding `: [T]`.
- Index read: `xs[i]` requires `xs: [T]` and `i: int`, yields `T`.
- Index write: `xs[i] = val` requires `xs: [T]`, `i: int`, `val: T`. Allowed on
  both `let` and `var` bindings (and function parameters).
- Negative indices and indices `>= len(xs)` trigger a friendly runtime error
  (see Section 6).

### Builtins
- `say(e)` — takes one argument of any type and prints its representation,
  returning nothing:
  - `int`, `float`, `bool`, `string`: same as Milestone 1.
  - `[T]` (array): prints `[elem1, elem2, ...]` (nested strings are quoted).
  - `struct`: prints `Name { field1: val1, field2: val2, ... }` (nested strings
    are quoted).
  - Formatting uses an **explicit stack** and tracks active ancestor handles,
    printing `<cycle>` if a reference cycle is encountered, so `say()` can
    never stack-overflow or loop forever.
- `len(xs)` (M2) — takes one argument of type `[T]`; returns `int` (current
  number of elements).
- `push(xs, val)` (M2) — takes `xs: [T]` (allowed on both `let` and `var`
  bindings, and function parameters) and `val: T`; appends `val` to `xs` in
  place; returns nothing.

### Control flow
- `if` requires a `bool` condition; `else if` chains are supported; both branches must agree on return behavior.
- `while` requires a `bool` condition.
- `break` and `continue` are allowed only inside `while` or `for-in` loops (compile error otherwise). Both release heap locals in every scope they leave before jumping (`for-in` `continue` jumps to the index increment step, and `break` releases the snapshotted array handle).
- `for x in xs { ... }` (M2):
  - `xs` must have type `[T]`.
  - `x` is a fresh immutable binding of type `T`, scoped to the loop body.
  - Before the loop begins, the runtime evaluates `xs` **once**, retains a
    hidden reference to that array handle, and captures `n = len(xs)`.
  - It iterates `i = 0 .. n - 1`, reading element `i` on each iteration and
    releasing `x` at the end of each iteration (and on early `return`).
  - Reassigning `xs` or calling `push(xs, ...)` inside the loop body cannot
    cause a use-after-free or an infinite loop.
  - The hidden array reference is released when the loop exits or on early
    `return`.

### Type inference summary
- `INT` -> `int`, `FLOAT` -> `float`, `STRING` -> `string`, `true`/`false` -> `bool`
- `let x = 5` infers `int`; `let x = 5.0` infers `float`
- `let x = add(1, 2)` infers the callee's return type
- `let p = Point { x: 1, y: 2 }` infers `Point`
- `let xs = [1, 2, 3]` infers `[int]`
- `let xs: [int] = []` uses the annotation `[int]`
- Arithmetic on `int` yields `int`; on `float` yields `float`; mixed
  `int + float` is a type error.

## 5. Memory ownership model (Milestone 2)

Kestrel uses **no garbage collector**. Value types are handled as follows:

- **Primitives (`int`, `float`, `bool`)**: stored directly as native Cranelift
  values (`i64`, `f64`, `i64`) and copied by value.
- **Heap values (`string`, `struct`, `[T]`)**: stored in the runtime's
  reference-counted object store and passed around as `i64` handles. Handle `0`
  is permanently reserved as empty/null (release/retain on `0` is a no-op).

### Shared reference semantics (aliasing)

When two variables point to the same array or struct, **both variables share
the same underlying object** (they do NOT deep-copy):

```kestrel
var a = [1, 2, 3]
var b = a        // a and b point to the SAME array (refcount = 2)
b[0] = 99        // mutates the shared array
say(a[0])        // prints 99
```

The same rule applies to structs:

```kestrel
var p = Point { x: 1, y: 2 }
var q = p        // p and q point to the SAME Point (refcount = 2)
q.x = 10
say(p.x)         // prints 10
```

Passing an array or struct to a function passes a reference to the same object
(so mutations inside the function are visible to the caller).

### Lifetime & no use-after-free / no leaks invariants

1. **Producers return an owned ref (+1)**: string literals, string concat,
   struct literals, and array literals.
2. **Reads retain (+1)** when yielding a heap value:
   - Reading a heap variable (`GetVar`) retains its handle.
   - Reading a heap struct field (`StructGet`) retains the field handle.
   - Reading a heap array element (`ArrayGet`) retains the element handle.
3. **Stores consume the new value and release the old value**:
   - `SetVar` releases the slot's previous handle (if any), then stores the new
     handle.
   - `StructSet` releases the field's previous handle (if any), then stores the
     new handle.
   - `ArraySet` releases the element's previous handle (if any), then stores the
     new handle.
   - `ArrayPush` takes ownership of the pushed value (no extra retain needed).
   - Self-assignment (`a = a`, `a[0] = a[0]`, `p.x = p.x`) is always safe because
     the read retains (+1) before the store releases (-1).
4. **Function calls**: callers pass owned refs (+1). Callees take ownership of
   their parameter slots and release all live heap local slots (including
   parameters) on `Return` / `ReturnVoid`.
5. **Expression statements (`Pop`)**: if the discarded expression has a heap
   type, release its handle immediately.
6. **Returns (`Return`)**: the returned expression already owns its own ref
   (+1 from producer or `GetVar`), so releasing all local slots before returning
   is safe even when returning a local variable.
7. **Block exit**: heap variables declared inside a block (or `for-in` loop
   iteration) are released and their slots zeroed when that block exits, so dead
   arrays/structs are freed promptly and not held past their scope.
8. **Iterative release**: when an array or struct's refcount hits `0`, the
   runtime drains its heap-typed children using an **explicit work stack**
   (`Vec<i64>`), never recursion, so even a 100,000-deep chain frees safely
   without overflowing the call stack. Freed handle IDs are returned to the
   free-list for reuse.
9. **Note on reference cycles**: pure reference counting frees all acyclic
   data immediately with zero leaks. Reference cycles (e.g. a struct containing
   an array that holds a reference back to itself) are not automatically
   collected in Milestone 2; cycle handling is deferred to the later memory
   management milestone.

### Unified runtime object store

Instead of separate handle spaces, `crates/runtime` stores all heap objects in
one `Store` with a single `free` list:

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
enum ValKind {
    Int,
    Float,
    Bool,
    Heap, // handle into Store (string / struct / array)
}

struct StructMeta {
    name: String,
    field_names: Vec<String>,
    field_kinds: Vec<ValKind>,
}

enum HeapObj {
    Str(String),
    Array {
        elem_kind: ValKind,
        items: Vec<i64>,
    },
    Struct {
        struct_id: usize,
        fields: Vec<i64>,
    },
}
```

Because `elem_kind` and `StructMeta::field_kinds` record whether each slot is
`ValKind::Heap` (and distinguish `Int`/`Float`/`Bool` for `say()`), a single
iterative `release(id)` frees strings, nested structs, and nested arrays safely
at any depth, and `say()` prints readable output for every type.

## 6. Runtime safety & error reporting

### Compile-time errors

Every compile error is reported as:

    file.ks:LINE:COL  message
    <caret line with a caret under the offending token>

followed by a plain-English reason and a suggested fix. `--json` on
`kestrel check` emits machine-readable errors.

### Runtime errors (Milestone 2)

Checked in compiled code / runtime helpers so programs never crash with hardware
traps (`SIGFPE` / `STATUS_INTEGER_DIVIDE_BY_ZERO`) or Rust panics:

- **Integer divide / modulo by zero** (`a / b`, `a % b` where `b == 0`):
  checked before `sdiv`/`srem` in codegen.
- **Float divide by zero** (`a / b` where `b == 0.0`): checked before `fdiv`
  in codegen for beginner-friendly consistency.
- **Integer overflow edge case** (`i64::MIN / -1`, `i64::MIN % -1`): guarded
  before `sdiv`/`srem` to avoid x86 `#DE` trap.
- **Array index out of bounds** (`xs[i]` or `xs[i] = v` where `i < 0` or
  `i >= len(xs)`): checked inside runtime `array_get` / `array_set`.

When triggered, the runtime prints a friendly message to `stderr` with the
source file and line number, then exits cleanly with code `1`:

    runtime error at path/to/file.ks:12
      index 5 is out of bounds for array of length 3

    runtime error at path/to/file.ks:7
      division by zero is not allowed

To support this, codegen embeds the source filename as a read-only data symbol
and IR carries a `line: usize` alongside instructions (parallel `lines: Vec<usize>`
in `FunctionInstr`).
