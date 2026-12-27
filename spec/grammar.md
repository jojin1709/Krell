# Kestrel Language Specification (Milestone 1)

Status: **Draft for review** — Milestone 1 scope only (lexer, parser, type checker, IR, Cranelift codegen, CLI `new`/`check`/`build`/`run`).

## 1. Design goals

- Beginner-friendly: small keyword surface, readable names, no semicolons.
- Fast: tree-walking-free pipeline, native code via Cranelift.
- Memory-safe: the compiler must never panic on bad input; all errors are
  reported with file, line, caret and a suggested fix.
- Explicit over inference-heavy: `let` is immutable, `var` is mutable.

## 2. Lexical structure

| Element | Syntax |
|---|---|
| Comments | `//` to end of line; `/* ... */` (no nesting) |
| Identifier | `[A-Za-z_][A-Za-z0-9_]*` |
| Keywords | `fun`, `let`, `var`, `if`, `else`, `while`, `return` |
| Type names | `int`, `float`, `bool`, `string` (also keywords in type position) |
| Integer literal | `[0-9]+` |
| Float literal | `[0-9]+ '.' [0-9]+` |
| String literal | `"..."` with escapes `\"`, `\\`, `\n`, `\t`, `\r` |
| Symbols | `( ) { } , : = -> == != <= >= < > + - * / % !` |

No semicolons anywhere. Statements are separated by whitespace/newlines.

## 3. Grammar (EBNF)

```
program        := top-level*
top-level     := function

function      := "fun" IDENT "(" [ param ("," param)* ] ")"
                 [ "->" type ]
                 block

param         := IDENT ":" type

block         := "{" { statement } "}"

statement     := "let" IDENT "=" expr
               | "var" IDENT "=" expr
               | "if" "(" expr ")" block [ "else" block ]
               | "while" "(" expr ")" block
               | "return" [ expr ]
               | expr                       // expression statement

type          := "int" | "float" | "bool" | "string"

expr          := comparison
comparison    := additive ( ("==" | "!=" | "<" | "<=" | ">" | ">=") additive )?
additive      := multiplicative ( ("+" | "-") multiplicative )*
multiplicative:= unary ( ("*" | "/" | "%") unary )*
unary         := ("-" | "!") unary | postfix
postfix       := primary ( "(" [ expr ("," expr)* ] ")" )?
primary       := INT | FLOAT | STRING | "true" | "false"
               | IDENT
               | "(" expr ")"
```

`+` is overloaded: string `+` string concatenates; int/float `+` same kind
adds; mixed kinds are a type error. Comparison `< <= > >=` require both
sides to be int/float (or bool for `==`/`!=` only).

## 4. Semantics

### Bindings
- `let x = e` — immutable binding. The type is inferred from `e`.
- `var x = e` — mutable binding; `x = e2` may re-assign (same inferred type or widened? — Milestone 1: type must be compatible, i.e. assignable to the declared/inferred type).
- A `let` or `var` without an initializer is not part of Milestone 1.
- Shadowing is allowed only for `var` re-declaration in an inner scope? (Out of scope: no block scoping yet; all top-level lets are global.)

### Functions
- Parameters are typed; arguments must match exactly (int with int, etc.).
- Return type annotation optional. If omitted, the return type is inferred
  from the `return` expressions; all `return` expressions must agree.
- A function with no `return` statement is a procedure; it may not be used
  in an expression.
- `return` with no expression is only allowed for procedures.
- The special function `main()` is the entry point; `run` compiles and
  invokes it.

### Builtins
- `say(e)` — takes exactly one argument of any type; prints its
  representation and returns nothing.

### Control flow
- `if` requires a `bool` condition; both branches must have a common type
  (unification: if one branch has no value, the other branch's type wins;
  if both have values they must be equal).
- `while` requires a `bool` condition.

### Type inference summary
- INT -> int, FLOAT -> float, STRING -> string, true/false -> bool
- `let x = 5` infers int; `let x = 5.0` infers float
- `let x = add(1, 2)` infers the callee's return type
- Arithmetic on int yields int; on float yields float; mixed int+float is
  an error in Milestone 1.

## 5. Error reporting

Every error is reported as:

    file.ks:LINE:COL  message
    <caret line with a caret under the offending token>

followed by a plain-English reason and a suggested fix. `--json` on
`kestrel check` emits machine-readable errors.
