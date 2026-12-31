# Krell Language Specification (Milestone 1 + Milestone 2 + Milestone 3 Design)

Status:
- **Milestone 1** — implemented (lexer, parser, type checker, IR, Cranelift codegen, refcounted string runtime, CLI `new`/`check`/`build`/`run`).
- **Milestone 2** — implemented (structs, arrays, `for-in`, `else if`, `break`/`continue`, iterative refcounting, cycle-safe `say()`, checked OOB/div-zero errors, `thread_local!` slab store, Windows MSVC CI green).
- **Milestone 3** — **Design only (awaiting approval)** — modules/imports, explicit error handling, and maps.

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
| M3 Keywords | `import`, `as`, `fail`, `try`, `catch`, `or` |
| Type names | `int`, `float`, `bool`, `string` (also keywords in type position) |
| Integer literal | `[0-9]+` |
| Float literal | `[0-9]+ '.' [0-9]+` |
| String literal | `"..."` with escapes `\"`, `\\`, `\n`, `\t`, `\r` |
| Symbols | `( ) { } , : = -> == != <= >= < > + - * / % !` |
| M2 Symbols | `[ ] .` |

No semicolons anywhere. Statements are separated by whitespace/newlines.

## 3. Grammar (EBNF)

```ebnf
program        := import_decl* top-level*
import_decl    := "import" STRING [ "as" IDENT ]
top-level      := function | struct_def

struct_def     := "struct" IDENT "{" [ struct_field ("," struct_field)* ","? ] "}"
struct_field   := IDENT ":" type

function       := "fun" IDENT "(" [ param ("," param)* ] ")"
                  [ "->" ( type [ "!" ] | "!" ) ]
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
                | "fail" expr
                | lvalue "=" expr
                | expr                       // expression statement

lvalue         := IDENT ( "." IDENT | "[" expr "]" )*

type           := "int" | "float" | "bool" | "string"
                | [ IDENT "." ] IDENT        // declared struct type (optional module alias)
                | "[" type "]"               // array type
                | "map" "[" type "," type "]" // map type (M3)

expr           := error_handle
error_handle   := comparison ( "or" error_handle | "catch" IDENT block )?
comparison     := additive ( ("==" | "!=" | "<" | "<=" | ">" | ">=") additive )?
additive       := multiplicative ( ("+" | "-") multiplicative )*
multiplicative := unary ( ("*" | "/" | "%") unary )*
unary          := ("-" | "!" | "try") unary | postfix
postfix        := primary ( "(" [ expr ("," expr)* ] ")"
                          | "." IDENT
                          | "[" expr "]" )*
primary        := INT | FLOAT | STRING | "true" | "false"
                | struct_lit
                | array_lit
                | map_lit
                | IDENT
                | "(" expr ")"

struct_lit     := [ IDENT "." ] IDENT "{" [ field_init ("," field_init)* ","? ] "}"
field_init     := IDENT ":" expr

array_lit      := "[" [ expr ("," expr)* ","? ] "]"
map_lit        := "{" [ map_entry ("," map_entry)* ","? ] "}"
map_entry      := expr ":" expr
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

Krell uses **no garbage collector**. Value types are handled as follows:

- **Primitives (`int`, `float`, `bool`)**: stored directly as native Cranelift
  values (`i64`, `f64`, `i64`) and copied by value.
- **Heap values (`string`, `struct`, `[T]`)**: stored in the runtime's
  reference-counted object store and passed around as `i64` handles. Handle `0`
  is permanently reserved as empty/null (release/retain on `0` is a no-op).

### Shared reference semantics (aliasing)

When two variables point to the same array or struct, **both variables share
the same underlying object** (they do NOT deep-copy):

```krell
var a = [1, 2, 3]
var b = a        // a and b point to the SAME array (refcount = 2)
b[0] = 99        // mutates the shared array
say(a[0])        // prints 99
```

The same rule applies to structs:

```krell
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

    file.krl:LINE:COL  message
    <caret line with a caret under the offending token>

followed by a plain-English reason and a suggested fix. `--json` on
`krell check` emits machine-readable errors.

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

    runtime error at path/to/file.krl:12
      index 5 is out of bounds for array of length 3

    runtime error at path/to/file.krl:7
      division by zero is not allowed

To support this, codegen embeds the source filename as a read-only data symbol
and IR carries a `line: usize` alongside instructions (parallel `lines: Vec<usize>`
in `FunctionInstr`).

---

## 7. Milestone 3 Design — Modules, Error Handling, and Maps (awaiting approval)

### 7.1 Modules / Imports

#### Example code

```krell
// math.krl
struct Vec2 {
    x: int,
    y: int,
}

fun add(a: int, b: int) -> int {
    return a + b
}
```

```krell
// main.krl
import "math.krl"
import "utils/strings.krl" as str

fun main() {
    let v = math.Vec2 { x: 2, y: 3 }
    say(math.add(v.x, v.y))
    say(str.shout("ready"))
}
```

#### Rules
- Imports appear only at the top of a file and are resolved relative to the **importing file's directory**.
- Default alias is the file stem (`"math.krl"` → `math`, `"utils/strings.krl"` → `strings`). `as IDENT` overrides the alias.
- Module-qualified access: `mod.fn(...)` and `mod.Struct { ... }` / `mod.Struct`.
- All top-level `fun` and `struct` declarations in an imported file are accessible under its alias (visibility modifiers like `pub` are out of scope for M3).
- Only the entry file's `main()` runs; imported files may omit `main()` (if present, it is not invoked).
- **Diamond imports** (A imports B and C; both B and C import D) compile D **once**, cached by canonical path.

#### Compile errors
- **Missing file**: points at the `import` string literal with the resolved path and hint.
- **Circular import**: DFS `loading_stack` detects cycles and prints the full chain (`a.krl -> b.krl -> a.krl`).
- **Duplicate alias or duplicate import** in the same file.
- **Unknown module alias** or **unknown function/struct** in an imported module.

#### Runtime behaviour & memory ownership
- Zero runtime import cost: everything is statically resolved and compiled into one native `.exe` with mangled internal names (`__mod<id>_<name>`).
- Struct metadata for imported structs is registered in `krell_entry` alongside entry-file structs.
- Ownership ABI is identical to single-file programs (caller passes owned handles; callee releases locals on return).

#### Tests
- Basic import, `as` alias, nested subdirectory import, imported struct creation/field mutation.
- Diamond import (no duplicate symbol/metadata errors).
- Missing file error, circular import error (`a -> b -> a` and 3-file cycle), duplicate alias error, unknown member error.
- E2E with `KRELL_CHECK_LEAKS=1`.

---

### 7.2 Error Handling (Explicit, No Hidden Exceptions)

Errors are **visible in function return types** (`T !` or `!` for void-or-error) and carry a `string` error message in Milestone 3. There are no hidden exceptions and no stack unwinding.

#### Example code

```krell
fun divide(a: int, b: int) -> int ! {
    if (b == 0) {
        fail "cannot divide by zero"
    }
    return a / b
}

fun safe_ratio(a: int, b: int) -> int ! {
    let q = try divide(a, b)      // propagates error to caller
    return q * 2
}

fun save_item(name: string) -> ! {
    if (name == "") {
        fail "name cannot be empty"
    }
}

fun main() {
    // 1. Inline fallback with `or`
    let x = divide(10, 0) or 0
    say(x)

    // 2. Explicit handler block with `catch err { ... }`
    let y = divide(10, 2) catch err {
        say("oops: " + err)
        return
    }
    say(y)

    // 3. Handling a void-or-error (`!`) call
    save_item("note") catch err {
        say("save failed: " + err)
        return
    }
}
```

#### Rules
- `-> T !` means "returns `T` on success, or fails with a `string` error".
- `-> !` means "returns nothing on success, or fails with a `string` error".
- `fail expr` requires `expr: string` and is allowed only inside a function returning `T !` or `!`.
- `try expr` unwraps `T !` → `T` (or `!` → void) on success, and immediately returns the error to the caller on failure. Allowed only inside a function returning `U !` or `!`.
- `expr or fallback` unwraps `T !` → `T`, evaluating `fallback` (must have type `T`) only if `expr` failed.
- `expr catch err { ... }` unwraps `T !` → `T` (or `!` → void); on error, binds `err: string` (immutable, scoped to the block) and runs the block, which **must** end with `return`, `fail`, `break`, or `continue`.
- Returning a plain `T` inside a `-> T !` function automatically wraps it as `Ok(value)`.

#### Compile errors
- Using a `T !` value directly where `T` is expected (e.g. `say(divide(10, 2))` or `divide(10, 2) + 1`).
- Discarding a `T !` or `!` call result as a bare statement without `try`, `or`, or `catch`.
- Using `fail` or `try` inside a function whose return type does not end with `!`.
- `fail` with a non-`string` expression.
- `or` fallback whose type does not match `T`.
- `catch err { ... }` block that can fall through without exiting (`return`/`fail`/`break`/`continue`).

- **No hidden exceptions** and **no heap allocation on the success path** for fallible results (including future `m[k]` map lookups).
- `or` does not clash with any existing operator (Krell has no `||` operator).
- `main` may be declared `fun main() -> !`: if it fails, the runtime prints the error message to `stderr` and exits with code `1`.
- Ignoring a fallible result (`T !` or `!`) as a bare statement or passing it where `T` is expected is a compile error.
- `expr or fallback` is **short-circuiting**: `fallback` is evaluated **only** when `expr` fails.

#### Calling convention (zero-allocation success path)
- Every fallible function `fun f(...) -> T !` (or `-> !`) receives a hidden last parameter `err_out: *mut i64` pointing to a caller-owned stack slot initialized to `0`.
- **On success (`Ok`)**: leave `*err_out == 0` and return `T` directly in the normal return register (`rax` for `i64`/handle, `xmm0` for `f64`; void for `-> !`). Zero heap allocation occurs.
- **On failure (`Err`)**: store the owned error `string` handle into `*err_out` (non-zero handle) and return a dummy `0` (`0.0` for `f64`) that the caller ignores.
- Future map lookups `m[k]` use the exact same convention (`krell_rt_map_get(..., err_out: *mut i64) -> i64`).

#### Runtime behaviour & memory ownership
- No `HeapObj::Result` allocation is needed on either path — only the error `string` itself is a normal refcounted handle when an error actually happens.
- `try`: checks `err_slot != 0`; if set, releases all heap locals in the current function, writes `err_slot` into the caller's `err_out`, and returns immediately.
- `or`: branches on `err_slot != 0`; on success uses `val` and skips `fallback`; on error releases `err_slot` and evaluates `fallback`.
- `catch err { ... }`: branches on `err_slot != 0`; on error binds `err` (immutable `string`, owning `err_slot`), runs the exiting handler block, and releases `err` on exit.
- `main() -> !`: `krell_entry` passes a stack `err_slot = 0` to `main`; if `err_slot != 0` on return, calls `krell_rt_panic_error(err_slot)` which prints the error to `stderr` and exits with code `1`.
- `say()` on a fallible type is a compile error (caller must unwrap first).

#### Tests
- `divide` success/failure via `or` (confirming `fallback` does **not** run on success), `catch`, and `try` propagation across multiple functions.
- `fun main() -> !` exiting with code `1` and printing the error message to `stderr`.
- Void-or-error `-> !` functions.
- Heap value inside `T !` (e.g. `fun load() -> string !`, `-> [int] !`) verifying zero leaks on both `ok` and `err` paths with `KRELL_CHECK_LEAKS=1`.
- Compile errors: unhandled `T !` / `!`, `fail` outside fallible function, `try` outside fallible function, non-string `fail`, mismatched `or` type, falling through `catch`.

---

### 7.3 Maps

#### Example code

```krell
fun main() {
    let scores = { "alice": 10, "bob": 20 }
    scores["carol"] = 30
    scores["alice"] = 15

    say(len(scores))             // 3
    say(has(scores, "bob"))      // true
    say(scores)                  // {"alice": 15, "bob": 20, "carol": 30}

    // Missing key returns V ! (must be handled explicitly)
    let bob = scores["bob"] or 0
    let missing = scores["dave"] or -1
    say(bob)                     // 20
    say(missing)                 // -1

    // Iteration order is guaranteed insertion order
    for name in scores {
        say(name)
    }

    let ks = keys(scores)
    say(ks)                      // ["alice", "bob", "carol"]

    let removed = remove(scores, "bob")
    say(removed)                 // true

    let empty: map[string, int] = {}
    empty["x"] = 1
}
```

#### Rules
- Type syntax: `map[K, V]`.
- **Allowed key types (`K`)**: `int`, `bool`, and `string` (exact equality, deterministic hashing).
  - `float`, `struct`, `[T]`, `map`, and `T !` keys are **compile errors** in Milestone 3.
- **Value types (`V`)**: any non-void, non-fallible type (`int`, `float`, `bool`, `string`, `struct`, `[T]`, nested `map`).
- Empty literal `{}` requires an expected type annotation or context (just like `[]`).
- **Missing key behaviour**: reading `m[k]` returns **`V !`** (error string `"key not found"`), integrating directly with Section 7.2 (`or`, `catch`, `try`). Never crashes and never silently fabricates a zero value.
- Writing `m[k] = v` inserts or overwrites (allowed through both `let` and `var` bindings and parameters, matching M2).
- **Iteration order**: **insertion order**. Updating an existing key preserves its position; `remove(m, k)` removes it from the order.
- Builtins:
  - `len(m) -> int` (reuses `len`)
  - `has(m, k) -> bool`
  - `remove(m, k) -> bool` (returns `true` if key existed and was removed)
  - `keys(m) -> [K]` (returns a new array of keys in insertion order)
- `for k in m { ... }` iterates over keys (`k: K`, immutable, scoped to body) in insertion order, snapshotting the map handle and key array once before the loop.
- `say(m)` prints `{"k": v, ...}` using the iterative cycle-safe formatter (`<cycle>` on cycles, strings quoted).

#### Compile errors
- Disallowed key type (`map[float, int]`, `map[Point, int]`, `map[[int], int]`).
- Empty `{}` without a known expected type.
- Mismatched key or value types in literal, read, write, `has`, or `remove`.
- Using `m[k]` directly where `V` is expected (without `or`, `catch`, or `try`).

#### Runtime behaviour & memory ownership
- Stored in the unified `thread_local! RefCell<Store>` slab as `HeapObj::Map { key_kind, val_kind, entries: Vec<Option<(i64, i64)>>, index: HashMap<MapKey, usize>, live: usize }`.
- Removals write a `None` tombstone in $O(1)$ and compact only when `entries.len() > 64 && live * 2 < entries.len()`, keeping insertion order with amortized $O(1)$ `remove()`.
- Shared reference semantics (assigning `let b = a` shares the same map).
- Overwriting `m[k] = v` consumes `v` and releases the old value if `val_kind == ValKind::Heap`.
- `remove(m, k)` releases both the removed key (if heap) and value (if heap).
- Self-assignment `m[k] = (m[k] or fallback)` retains on read before releasing on write.
- **Iterative release**: when a map's refcount hits `0`, `release()` pushes all heap-typed keys and values onto the explicit `Vec<i64>` work stack.

#### Tests
- Literal, empty `{}` with annotation, insert/overwrite, `len`, `has`, `remove`, `keys`, insertion-order `for-in`.
- Missing key handled via `or`, `catch`, and `try`.
- Nested maps (`map[string, [int]]`, `map[string, Point]`), aliasing, `say()` formatting + cycle detection.
- Mutating map during `for-in` (snapshot prevents UAF / infinite loop).
- Compile errors: invalid key types, empty `{}` without type, unhandled `m[k]`, type mismatches.
- E2E with `KRELL_CHECK_LEAKS=1` (zero live heap objects at exit).

---

## 8. Pre-Milestone 4 Usability Additions

- **Parser depth & stack**: `MAX_DEPTH = 128`, executed on an 8 MB stack thread. `else if` chains are parsed iteratively so 100+ branches do not consume recursion depth.
- **Logical operators**: `&&` (precedence 2) and `||` (precedence 1) require `bool` operands, return `bool`, and short-circuit (the right-hand side is not evaluated when the left-hand side determines the result).
- **`str(x)` builtin**: converts `int`, `float`, or `bool` to `string`.
- **`pop(xs)` and `remove_at(xs, i)` builtins**: remove and return an element from `[T]`. `pop()` on an empty array and `remove_at()` out of bounds print a friendly runtime error with file and line and exit `1`.
- **Void `catch` fallthrough**: for a void fallible call (`-> !`), the `catch err { ... }` block may fall through without `return`/`fail`/`break`/`continue`. Value-returning `catch` blocks (`-> T !`) must still diverge.
- **CLI**: `krell build [-o <path>] <file>` writes the compiled executable to `<path>`.

---

## 9. Milestone 4 Builtins

### Strings (Unicode-aware)
- `len(s: string) -> int` counts Unicode scalar values (`chars().count()`).
- `substr(s: string, start: int, count: int) -> string` slices by Unicode scalar value offset and count; negative or out-of-range indices print a friendly runtime error with file and line and exit `1`.
- `trim`, `to_upper`, `to_lower`, `contains`, `starts_with`, `ends_with`, `replace`.
- `split(s: string, sep: string) -> [string] !` fails with `"split separator cannot be empty"` when `sep == ""`.
- `parse_int(s: string) -> int !`, `parse_float(s: string) -> float !`.

### Math & Conversions
- `abs` (`int -> int` or `float -> float`), `min`/`max` (matching `int` or `float`), `floor`, `ceil`, `round`, `pow`.
- `sqrt(x: float) -> float` returns `NaN` for negative inputs (IEEE 754).
- `to_float(x: int) -> float`.
- `to_int(x: float) -> int !` fails on `NaN`, `±Infinity`, or values outside `[i64::MIN, i64::MAX]`.

### File I/O & Keyboard Input
- `read_file(path: string) -> string !`
- `write_file(path: string, content: string) -> !`
- `append_file(path: string, content: string) -> !`
- `file_exists(path: string) -> bool`
- `input(prompt: string) -> string !` (prints prompt, flushes stdout, strips trailing `\r\n`/`\n`, fails on EOF or I/O error).

### JSON (`serde_json`)
- Opaque built-in `json` type backed by `serde_json::Value`.
- `json_parse(text) -> json !`, `json_stringify(v) -> string`.
- `json_object() -> json`, `json_array() -> json`.
- `json_from_str`, `json_from_int`, `json_from_float`, `json_from_bool`.
- `json_get(obj, key) -> json !`, `json_at(arr, idx) -> json !`.
- `json_as_string`, `json_as_int`, `json_as_float`, `json_as_bool` (all fallible `!`).
- `json_set(obj, key, val) -> !` and `json_push(arr, val) -> !` **deep-copy** `val` so reference cycles are impossible, and reject nesting beyond `MAX_JSON_DEPTH = 128`.

---

## 10. Milestone 5 Design — Resource Contracts (awaiting approval)

Resource Contracts let developers place explicit **memory** and **step** budgets on a function with an `@limit(...)` attribute. The contract is a **runtime-enforced safety guardrail** backed by compile-time validation — not a static proof of termination or total OS memory usage.

### 10.1 Syntax & Grammar

```ebnf
annotation     := "@" IDENT "(" [ ann_arg ("," ann_arg)* ","? ] ")"
ann_arg        := IDENT ":" ( SIZE_LIT | INT )
SIZE_LIT       := INT_UNDERSCORE ( "B" | "KB" | "MB" | "GB" )
INT_UNDERSCORE := [0-9][0-9_]*

function       := annotation*
                  "fun" IDENT "(" [ param ("," param)* ] ")"
                  [ "->" ( type [ "!" ] | "!" ) ]
                  block
```

Size units use binary powers of two (`1KB = 1024`, `1MB = 1_048_576`, `1GB = 1_073_741_824`). Underscores are allowed in integer literals (`1_000_000`). Both keys are optional, but `@limit(...)` must specify at least one of `memory` or `steps`.

#### Example

```krell
@limit(memory: 64MB, steps: 1_000_000)
fun process(items: [int]) -> int ! {
    var total = 0
    for x in items {
        total = total + x
    }
    return total
}

@limit(steps: 10_000)
fun spin() {
    var i = 0
    while (true) {
        i = i + 1
    }
}

fun main() {
    let ans = process([1, 2, 3]) catch err {
        say("stopped: " + err)
        return
    }
    say(ans)
}
```

### 10.2 Compile-Time vs Runtime Checks

| Check | When | Details |
|---|---|---|
| Attribute name & syntax | Compile time | Unknown attribute (anything other than `@limit` in Stage 5.1) is a compile error. |
| Argument names & duplicates | Compile time | Only `memory` and `steps` are accepted; duplicate keys or empty `@limit()` are compile errors. |
| Positive constant bounds | Compile time | Values must be compile-time integer/size constants `> 0` that fit in `u64`. Dynamic expressions are rejected. |
| Function-only placement | Compile time | `@limit` may only decorate a `fun` declaration (not `struct`, statements, or `import`). |
| Statically obvious nesting conflict | Compile time | If a `@limit` function calls another `@limit` function whose constant bound is **larger** than its own, warn or note that the tighter outer bound always wins at runtime. |
| Actual memory usage | **Runtime only** | Krell cannot statically predict input sizes, loop counts, string lengths, or map growth. |
| Actual step count | **Runtime only** | Determining whether an arbitrary function terminates within `N` steps is undecidable (halting problem). |

### 10.3 How Memory and Steps Are Counted

#### Memory (`memory: <size>`)
- Tracked per active contract frame in the runtime's `thread_local! RefCell<Store>` as **live heap bytes** currently held by objects allocated inside the contract scope:
  - `string`: UTF-8 buffer byte length + small fixed header estimate.
  - `[T]` (`Array`): `capacity * 8` bytes + fixed header estimate.
  - `struct`: `field_count * 8` bytes + fixed header estimate.
  - `map[K, V]`: `entries.len() * 16` bytes + hash-index overhead estimate.
  - `json`: estimated byte size of the `serde_json::Value` tree at parse/clone time.
- When an object allocated under a contract is freed (refcount reaches `0`), its tracked bytes are subtracted.
- **Not counted**: the OS call stack, executable code/static data, temporary Rust allocator buffers inside `serde_json`/`std::fs`, and heap objects **already alive before** entering the contract (though reading/copying them creates new tracked allocations).
- Memory limit checks happen on **allocation/growth** (`string_new`/`concat`, `struct_new`, `array_new`/`push`, `map_new`/grow, `json_parse`/`json_set`/`json_push`).

#### Steps (`steps: <count>`)
- A **step** is counted at two deterministic points:
  1. Every **function call entry** (including recursive calls).
  2. Every **loop back-edge** (`while` and `for-in` iterations).
- Counting only calls and loop back-edges (not every IR opcode) keeps instrumentation simple, predictable for users, and low-overhead.
- Each contract frame stores a `steps_remaining: u64` counter. Entering a call or repeating a loop decrements the active counter by `1`; hitting `0` triggers a limit violation.

### 10.4 What Happens When a Limit Is Hit

- **For non-fallible functions (`fun f()`)**: the runtime prints a friendly error to `stderr` with the source file, line number, function name, and which limit was exceeded, then exits cleanly with code `1`:
  ```text
  runtime error at path/to/file.krl:14
    step limit exceeded in 'spin' (limit: 10000 steps)
  ```
  ```text
  runtime error at path/to/file.krl:22
    memory limit exceeded in 'process' (limit: 64 MB)
  ```
- **For fallible functions (`fun f() -> T !` or `-> !`)**:
  - **Stage 5.1 default**: same clean runtime termination with exit code `1` (guaranteed uncatchable budget enforcement — a buggy callee cannot swallow its own limit violation with `or`).
  - **Optional future extension**: opt-in catchable errors (`@limit(..., on_exceed: fail)`) can be considered after Stage 5.1 if real programs need recovery.
- On contract exit (normal return or early `return`), the contract frame is popped from the runtime's contract stack and all normal heap refcount releases still run.

### 10.5 Nested Limits

When a function `outer()` with `@limit(memory: 64MB, steps: 1_000_000)` calls `inner()` with `@limit(memory: 16MB, steps: 50_000)`:

- **Tighten only, never loosen**: effective limits are `min(outer_remaining, inner_limit)`. An inner function with `@limit(steps: 10_000_000)` inside a `1_000_000`-step outer limit **cannot** raise the outer budget.
- **Shared accounting**: every step and every live byte allocated inside `inner()` counts against **both** `inner()`'s limit and `outer()`'s remaining budget.
- When `inner()` returns normally:
  - Its own frame is popped.
  - `outer()`'s `steps_remaining` reflects the steps `inner()` actually consumed.
  - Any heap objects `inner()` returned to `outer()` remain counted against `outer()`'s live memory budget until freed.
- Unannotated helper functions called by a `@limit` function automatically inherit the caller's active contract (both memory and steps).

### 10.6 Speed Cost When Not Used

- **Programs with no `@limit` annotations**: the runtime keeps a single thread-local `active_contracts: u32` counter (initialized to `0`) / `current_budget: *mut Budget`.
  - **Loop back-edges**: codegen only emits step-counter decrement calls inside `@limit` functions **or** functions reachable from a `@limit` function. If no `@limit` exists in the program, **zero** extra instructions are emitted in loops or calls — **0% runtime overhead**.
  - **Heap allocations**: when any `@limit` exists in the program, each allocation checks a single predicted-not-taken branch (`if active_contracts > 0`). When no `@limit` is present in the program, the allocation tracking branch is still just one cold thread-local check (or compiled out completely behind a module-level `has_limits` flag).
- Exact overhead numbers will be benchmarked during implementation before claiming percentages.

### 10.7 What We Cannot Prove (Honest Limits)

Krell explicitly does **not** guarantee:
- **Static termination or memory proofs**: `@limit` is a runtime circuit-breaker, not a formal proof. A program can still hit a limit on certain inputs at runtime.
- **Hard OS RSS caps**: the memory counter tracks Krell's own `Store` heap objects (with reasonable size estimates), **not** total process virtual memory, stack frames, `lld`/runtime code pages, or transient Rust library allocations inside `serde_json` or `std::fs`.
- **Wall-clock time limits**: `steps` counts calls and loop back-edges, not nanoseconds. A single huge `read_file` or `json_parse` call executes inside Rust and is not preempted mid-call.
- **Multi-threaded isolation**: the runtime is currently single-threaded.

### 10.8 Later Stage Proposal — File & Network Permissions (Stage 5.2+)

As a **separate future stage** (not part of Stage 5.1), capability annotations would restrict side effects explicitly on functions:

```krell
@allow(fs.read: "data/", net: false)
fun load_report(name: string) -> string ! {
    return try read_file("data/" + name)
}
```

- Default-deny inside annotated scopes: calling `write_file` inside a function marked `@allow(fs.read: "...")` is a **compile error** when statically visible, and a **runtime permission error** for dynamic paths (e.g. rejecting `../` path traversal outside `"data/"`).
- Nested permission scopes follow the same **tighten-only** rule as `@limit`.
- Network permissions wait until Krell actually has networking APIs in the standard library.
- Because `main()` without `@allow` remains unrestricted, existing Milestone 1–4 programs keep working without changes.

### 10.9 Planned Build Order (when approved)

1. **`lexer`**: `@` (`At`), underscore-separated integer literals (`1_000_000`), size unit suffixes (`B`/`KB`/`MB`/`GB`).
2. **`parser`**: `Annotation` AST node on `FunctionDef`; parse `@limit(memory: ..., steps: ...)`.
3. **`types`**: validate attribute name, allowed keys, positive constant bounds, function-only placement.
4. **`ir`**: carry `LimitContract { max_memory: Option<u64>, max_steps: Option<u64> }` on `FunctionInstr`; emit step-check markers at loop back-edges and call entries (only when program uses `@limit`).
5. **`runtime`**: thread-local contract stack, byte tracking on `Store` alloc/free, step decrement helper, friendly `stderr` error + exit `1`.
6. **`codegen`**: push/pop contract frame around `@limit` functions; emit step checks on call entries & loop back-edges when `program.has_limits`.
7. **`cli` & E2E tests**: step limit exceeded, memory limit exceeded, nested tighten-only limits, unannotated helper inheriting caller's budget, zero-overhead check when unused, and `KRELL_CHECK_LEAKS=1` verification.

## 11. Implemented v0.6.0–v0.7.0 Additions

- **Checked signed integer arithmetic**: `+`, `-`, `*` emit Cranelift `sadd_overflow` / `ssub_overflow` / `smul_overflow`. Division and modulo guard `rhs == 0` and `i64::MIN / -1` (`i64::MIN % -1`). Any overflow prints `runtime error at <file>:<line>` / `integer overflow` with a stack trace and exits with code `1`.
- **Enums & exhaustive `match`**: `enum` declarations (including `pub enum`), `Enum.Variant` tags (zero-heap `i64`), and `match` statements on enums, `int`, `string`, and `bool` with wildcard `_` and exhaustiveness checking.
- **f-strings**: `f"... {expr} ..."` interpolation strings with `{{` / `}}` literal braces.
- **Networking & server builtins**: `http_serve(addr, body, max_requests) -> !`, `tcp_listen`, `tcp_accept`, `tcp_read`, `tcp_write`, and `tcp_close`, enforcing `@allow(net: ...)`.
- **CSV & Regex builtins**:
  - `csv_parse(text: string) -> [[string]]` parses RFC-4180-style CSV incrementally into `Store` (unclosed quotes do not crash or hang), charging `@limit(memory)` per row and `@limit(steps)` per row and every 64 characters.
  - `regex_match(pattern, text) -> bool` and `regex_replace(pattern, text, replacement) -> string` match Unicode scalar values (`chars()`, including Malayalam), support `. ^ $ * + ? [...] \d \w \s`, collapse consecutive duplicate `*` atoms, cap compiled patterns at `512` tokens, use a memoized `(token, index)` table (capped at 2 MB), and charge `@limit(steps)` during matching and replacement.
- **Project manifest (`krell.toml`)**: `[package]` (`name`, `version`, `entry`) and `[dependencies]` local path entries (`name = { path = "../dir" }` or `name = "../file.krl"`).
- **`@derive(json)` on structs**: annotating a struct with `@derive(json)` generates `<Struct>__to_json(self: <Struct>) -> json !` (callable as `u.to_json()`) and `<Struct>_from_json(j: json) -> <Struct> !`. Supported field types: `int`, `float`, `bool`, `string`, `json`, and nested `@derive(json)` structs. Unsupported field types (arrays, maps, enums, or structs without `@derive(json)`) produce a compile error with a suggested fix.
- **Scoped / structured concurrency**:
  - `scope(worker_or_lambda)`: runs a zero-arg `fun` or inline `fun() { ... }` in a structured concurrency scope; every `spawn(...)` created directly inside the scope is deterministically joined when the scope exits (including on unwind/error).
  - `race(a, b) -> int`: runs two zero-arg functions or inline lambdas concurrently with inherited `@allow` and `@limit` budgets, waits for the first to finish, joins both before returning so neither can outlive the call, and returns `0` or `1`.
  - `join_timeout(handle: int, timeout_ms: int) -> bool !`: waits up to `timeout_ms` ms for a spawned thread handle; returns `true` if completed and joined, `false` if timed out (leaving the handle tracked for a later `join` or enclosing `scope` exit), and errors if `timeout_ms < 0`.
- **Test-scoped `fs`/`net` mocking (`krell test` only)**:
  - `mock_fs(path: string, content: string)`, `mock_http(url: string, response: string)`, and `mock_reset()` register/clear in-memory mocks for `file_exists`, `read_file`, `write_file`, `append_file`, `http_get`, `http_post`, and `http_stream_open`.
  - Mocks are **only** active when `krell test` runs (`KRELL_TEST_MODE=1`). Calling `mock_*` in normal `krell run`/`krell build` binaries fails immediately with a runtime error.
  - `@allow` permission checks always run **before** mock lookup, so mocks can never bypass a denied capability or path restriction.
- **Property-based testing (`krell test`)**:
  - Deterministic generators (`SplitMix64`, seeded by `prop_seed(seed)` or `krell test --seed <u64>` / `KRELL_TEST_SEED`): `prop_int(min, max) -> int`, `prop_float(min, max) -> float`, `prop_bool() -> bool`, `prop_string(max_len) -> string`, and `prop_int_array(max_len, min, max) -> [int]`.
  - `prop_check_int(name: string, cases: int, min: int, max: int, pred: fun(int) -> bool) -> bool`: runs `cases` deterministic trials; on failure, shrinks toward `0` to find a minimal counterexample, prints `PROPERTY FAILED [<name>]: seed=<seed> cases=<n> counterexample=<val>` to stderr, and returns `false`.
  - `krell test [path] [--json] [--seed <u64>]`: emits machine-readable JSON reports including `property` (`name`, `seed`, `cases`, `counterexample`) on failing property checks.
- **Minimal C ABI FFI (`extern "C"`)**:
  - Top-level syntax: `extern "C" fun name(arg: Type, ...) -> RetType` (no body, no `!` fallible marker).
  - Supported C ABI primitive types: `int` (`i64`), `float` (`f64`), `bool` (passed as `i64`, returned normalized to `0`/`1`), `string` (marshalled to a temporary NUL-terminated UTF-8 C string and freed immediately after the call; borrowed `const char*` returns are copied into a Krell string), `ptr` (opaque native pointer handle, not usable in integer arithmetic), and `void` return.
  - External library linking: pass repeatable `--link <lib>` and `--link-path <dir>` flags to `krell build`, `krell run`, or `krell test`, or declare `[link]` (`libs = [...]`, `paths = [...]`) in `krell.toml`. Missing libraries report a clear linker error with a hint.
  - Krell's hidden `err_out` pointer is **never** passed to `extern "C"` functions.
  - FFI calls execute directly via Cranelift `Linkage::Import` using the platform C calling convention and **step outside Krell's runtime `@limit` and memory-safety guarantees**.
  - **Restriction check (`v0.11.1`):** calling an `extern "C"` function inside any function annotated with `@allow` or `@limit` is a **compile error**, including transitively through helper functions, inline lambdas, `spawn`/`scope`/`race`, `map`/`filter`/`reduce`, and imported modules.
- **Monomorphized generic functions**:
  - Syntax: `fun name[T, U](a: T, b: U) -> R` (including fallible `-> R !` and generic types inside `[T]` / `map[K, V]`).
  - Type arguments are inferred at each call site and monomorphized before IR lowering and Cranelift codegen — zero runtime boxing, exact `err_out` ABI, and exact RC refcounting.
  - Conflicting type bindings, wrong arity, uninferred type parameters, and invalid operations on instantiated bodies are rejected at compile time with clear diagnostics.
- **Streaming HTTP / SSE client**:
  - `http_stream_open(method: string, url: string, body: string) -> int !`: opens a streaming HTTP/HTTPS connection (`"GET"` or `"POST"`, sending `Accept: text/event-stream, */*`), enforcing `@allow(net: ...)` and `@limit(steps: ...)`. Supports in-memory line-by-line streaming mocks via `mock_http(url, response)` when `KRELL_TEST_MODE=1`.
  - `http_stream_next(handle: int) -> string !`: reads the next line/chunk (up to 1 MiB safety cap). Preserves trailing `"\n"` (normalizing `"\r\n"` to `"\n"`) so blank SSE event separators (`"\n"`) remain distinguishable from true EOF (`""`). Re-checks `@allow(net: ...)` and charges `@limit(steps/memory: ...)` on every chunk.
  - `http_stream_close(handle: int)`: closes and releases the stream handle (idempotent; safe on already-closed handles).
  - `http_request_headers(method: string, url: string, body: string, headers: map[string, string]) -> string !`: sends custom HTTP headers (e.g. `Authorization: Bearer ...`, `Content-Type`) over HTTP/HTTPS, enforcing `@allow(net: ...)` and `@limit(steps: ...)` and supporting `mock_http` under `KRELL_TEST_MODE=1`.
  - `http_last_status() -> int`: returns the HTTP status code of the most recent request on the current thread (`0` if none; mocked responses default to `200`).
- **Generic structs & enums (`v0.12.0`)**:
  - Supports `struct Box[T] { value: T }`, `struct Pair[A, B] { first: A, second: B }`, `enum Option[T] { Some, None }`, and `enum Result[T, E] { Ok, Err }`. Monomorphized before type-checking and IR lowering with zero boxing.
- **Minimal `wasm32` build target (`krell build --target wasm32`)**:
  - Emits a standalone WebAssembly 1.0 MVP binary (`.wasm`, magic `\0asm\x01\x00\x00\x00`) with linear memory (`memory`), exported bump allocator (`__krell_alloc`), UTF-8 data section, struct/array memory ops, and fallible `-> T !` error ABI (`$err_slot` global).
  - Rejected with explicit compile errors on `wasm32`: host-bound builtins (`fs`, `net`, threads, `env`/`args`/`input`/`time_ms`/`sleep`, `mock_*`, `prop_*`), and `extern "C"` FFI.
- **Safety limits note**: `@limit` and `@allow` are runtime safety guardrails, **not** a secure sandbox against untrusted native code.




