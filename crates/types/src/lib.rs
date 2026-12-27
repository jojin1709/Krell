//! Kestrel type checker.
//!
//! Walks the AST produced by the parser and checks:
//! - variable declarations (`let` immutable, `var` mutable) and assignments
//! - type inference for `let`/`var` initializers
//! - arithmetic/comparison operator type rules
//! - function arity and argument/return type matching
//! - `if`/`else` branch type agreement and boolean conditions
//!
//! The checker never panics; all problems are reported as `Diagnostic`.

use parser::{BinOp, Expr, ExprKind, Function, Program, Span, Stmt, StmtKind, TypeName, UnaryOp};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Int,
    Float,
    Bool,
    String,
    None,
}

impl Type {
    pub fn name(&self) -> &'static str {
        match self {
            Type::Int => "int",
            Type::Float => "float",
            Type::Bool => "bool",
            Type::String => "string",
            Type::None => "no value",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub message: String,
    pub line: usize,
    pub col: usize,
    pub help: String,
}

fn diag(span: Span, message: impl Into<String>, help: impl Into<String>) -> Diagnostic {
    Diagnostic {
        message: message.into(),
        line: span.line,
        col: span.col,
        help: help.into(),
    }
}

struct Binding {
    ty: Type,
    mutable: bool,
}

struct FnCtx {
    declared: Option<Type>,
    inferred: Option<Type>,
}

struct Checker {
    scopes: Vec<HashMap<String, Binding>>,
    funcs: HashMap<String, Function>,
}

impl Checker {
    fn new(program: &Program) -> Checker {
        let mut funcs = HashMap::new();
        for f in &program.functions {
            funcs.insert(f.name.clone(), f.clone());
        }
        Checker {
            scopes: vec![HashMap::new()],
            funcs,
        }
    }

    fn type_of_type_name(t: &TypeName) -> Type {
        match t {
            TypeName::Int => Type::Int,
            TypeName::Float => Type::Float,
            TypeName::Bool => Type::Bool,
            TypeName::String => Type::String,
            TypeName::Named(_) | TypeName::Array(_) => Type::None,
        }
    }

    fn check_program(&mut self) -> Result<(), Diagnostic> {
        let names: Vec<String> = self.funcs.keys().cloned().collect();
        for name in names {
            let f = self.funcs.get(&name).unwrap().clone();
            self.check_function(&f)?;
        }
        if !self.funcs.contains_key("main") {
            return Err(Diagnostic {
                message: "no 'main' function found".to_string(),
                line: 1,
                col: 1,
                help: "Add a `fun main() { ... }` function as the program entry point.".to_string(),
            });
        }
        Ok(())
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
    }
    fn declare(&mut self, name: String, binding: Binding) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, binding);
        }
    }
    fn lookup(&self, name: &str) -> Option<&Binding> {
        for scope in self.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(b);
            }
        }
        None
    }

    fn check_function(&mut self, f: &Function) -> Result<(), Diagnostic> {
        self.scopes.clear();
        self.scopes.push(HashMap::new());
        for (name, ty, _) in &f.params {
            self.declare(
                name.clone(),
                Binding {
                    ty: Self::type_of_type_name(ty),
                    mutable: false,
                },
            );
        }
        let declared = f.ret.as_ref().map(Self::type_of_type_name);
        let mut ctx = FnCtx {
            declared,
            inferred: None,
        };
        self.check_block(&f.body, &mut ctx)?;
        let _ = declared; // return completeness is not enforced in milestone 1
        Ok(())
    }

    fn check_block(&mut self, stmts: &[Stmt], ctx: &mut FnCtx) -> Result<Option<Type>, Diagnostic> {
        self.push_scope();
        let mut last: Option<Type> = None;
        for s in stmts {
            last = self.check_stmt(s, ctx)?;
        }
        self.pop_scope();
        Ok(last)
    }

    fn check_stmt(&mut self, s: &Stmt, ctx: &mut FnCtx) -> Result<Option<Type>, Diagnostic> {
        match &s.kind {
            StmtKind::Let { name, expr, .. } => {
                let t = self.check_expr(expr)?;
                if t == Type::None {
                    return Err(diag(
                        expr.span,
                        "cannot bind a void value to a variable",
                        "This expression does not produce a value.",
                    ));
                }
                if self.scopes.last().is_some_and(|sc| sc.contains_key(name)) {
                    return Err(diag(
                        s.span,
                        format!("variable '{}' is already declared in this scope", name),
                        "Use a different name, or assign to the existing variable.",
                    ));
                }
                self.declare(
                    name.clone(),
                    Binding {
                        ty: t,
                        mutable: false,
                    },
                );
                Ok(None)
            }
            StmtKind::VarDecl { name, expr, .. } => {
                let t = self.check_expr(expr)?;
                if t == Type::None {
                    return Err(diag(
                        expr.span,
                        "cannot bind a void value to a variable",
                        "This expression does not produce a value.",
                    ));
                }
                if self.scopes.last().is_some_and(|sc| sc.contains_key(name)) {
                    return Err(diag(
                        s.span,
                        format!("variable '{}' is already declared in this scope", name),
                        "Use a different name, or assign to the existing variable.",
                    ));
                }
                self.declare(
                    name.clone(),
                    Binding {
                        ty: t,
                        mutable: true,
                    },
                );
                Ok(None)
            }
            StmtKind::Assign { name, expr } => {
                let t = self.check_expr(expr)?;
                let Some(b) = self.lookup(name) else {
                    return Err(diag(
                        s.span,
                        format!("unknown variable '{}'", name),
                        "Declare it first with `let` or `var`, or check the spelling.",
                    ));
                };
                if !b.mutable {
                    return Err(diag(
                        s.span,
                        format!("'{}' is immutable and cannot be assigned", name),
                        "Use `var` instead of `let` if you need to change it.",
                    ));
                }
                let bty = b.ty;
                if bty != t {
                    return Err(diag(
                        expr.span,
                        format!(
                            "cannot assign {} to variable '{}' of type {}",
                            t.name(),
                            name,
                            bty.name()
                        ),
                        "Make sure the new value has the same type as the variable.",
                    ));
                }
                Ok(None)
            }
            StmtKind::ExprStmt { expr } => {
                self.check_expr(expr)?;
                Ok(None)
            }
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                let ct = self.check_expr(cond)?;
                if ct != Type::Bool {
                    return Err(diag(
                        cond.span,
                        format!("'if' condition must be a bool, found {}", ct.name()),
                        "Use a comparison like `x == 1` or a bool value.",
                    ));
                }
                let then_t = self.check_block(then, ctx)?;
                if let Some(else_stmts) = else_branch {
                    let else_t = self.check_block(else_stmts, ctx)?;
                    if let (Some(a), Some(b)) = (then_t, else_t) {
                        if a != b {
                            return Err(diag(
                                s.span,
                                format!(
                                    "'if' branches return different types ({} and {})",
                                    a.name(),
                                    b.name()
                                ),
                                "Make both branches return the same type.",
                            ));
                        }
                    }
                }
                Ok(None)
            }
            StmtKind::While { cond, body } => {
                let ct = self.check_expr(cond)?;
                if ct != Type::Bool {
                    return Err(diag(
                        cond.span,
                        format!("'while' condition must be a bool, found {}", ct.name()),
                        "Use a comparison like `i < 10`.",
                    ));
                }
                self.check_block(body, ctx)?;
                Ok(None)
            }
            StmtKind::AssignPath { .. } | StmtKind::ForIn { .. } => Err(diag(
                s.span,
                "structs and arrays are not supported in the type checker yet",
                "Milestone 2 type checking will be added in the next step.",
            )),
            StmtKind::Return { expr } => {
                let t = if let Some(e) = expr {
                    self.check_expr(e)?
                } else {
                    Type::None
                };
                if let Some(declared) = ctx.declared {
                    if t != declared {
                        return Err(diag(
                            s.span,
                            format!(
                                "return type mismatch: expected {}, found {}",
                                declared.name(),
                                t.name()
                            ),
                            "Make the returned value match the function's declared return type.",
                        ));
                    }
                } else if let Some(inf) = ctx.inferred {
                    if inf != t {
                        return Err(diag(
                            s.span,
                            format!(
                                "return type mismatch: expected {}, found {}",
                                inf.name(),
                                t.name()
                            ),
                            "All return statements in a function must return the same type.",
                        ));
                    }
                } else {
                    ctx.inferred = Some(t);
                }
                Ok(Some(t))
            }
        }
    }

    fn check_expr(&mut self, e: &Expr) -> Result<Type, Diagnostic> {
        match &e.kind {
            ExprKind::Int(_) => Ok(Type::Int),
            ExprKind::Float(_) => Ok(Type::Float),
            ExprKind::Str(_) => Ok(Type::String),
            ExprKind::Bool(_) => Ok(Type::Bool),
            ExprKind::StructLit { .. }
            | ExprKind::ArrayLit { .. }
            | ExprKind::Field { .. }
            | ExprKind::Index { .. } => Err(diag(
                e.span,
                "structs and arrays are not supported in the type checker yet",
                "Milestone 2 type checking will be added in the next step.",
            )),
            ExprKind::Var(name) => {
                if let Some(b) = self.lookup(name) {
                    return Ok(b.ty);
                }
                Err(diag(
                    e.span,
                    format!("unknown variable '{}'", name),
                    "Declare it with `let` or `var` before using it.",
                ))
            }
            ExprKind::Unary { op, operand } => {
                let t = self.check_expr(operand)?;
                match op {
                    UnaryOp::Neg => {
                        if t == Type::Int || t == Type::Float {
                            Ok(t)
                        } else {
                            Err(diag(
                                e.span,
                                format!("'-' expects a number, found {}", t.name()),
                                "Use '-' only on int or float values.",
                            ))
                        }
                    }
                    UnaryOp::Not => {
                        if t == Type::Bool {
                            Ok(Type::Bool)
                        } else {
                            Err(diag(
                                e.span,
                                format!("'!' expects a bool, found {}", t.name()),
                                "Use '!' only on bool values.",
                            ))
                        }
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lt = self.check_expr(lhs)?;
                let rt = self.check_expr(rhs)?;
                match op {
                    BinOp::Add => {
                        if (lt == Type::Int && rt == Type::Int)
                            || (lt == Type::Float && rt == Type::Float)
                            || (lt == Type::String && rt == Type::String)
                        {
                            Ok(lt)
                        } else {
                            Err(diag(
                                e.span,
                                format!(
                                    "operator '+' requires two ints, two floats or two strings, found {} and {}",
                                    lt.name(),
                                    rt.name()
                                ),
                                "Use matching types on both sides of '+'.",
                            ))
                        }
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        if (lt == Type::Int && rt == Type::Int)
                            || (lt == Type::Float && rt == Type::Float)
                        {
                            Ok(lt)
                        } else {
                            Err(diag(
                                e.span,
                                format!(
                                    "arithmetic operator requires two ints or two floats, found {} and {}",
                                    lt.name(),
                                    rt.name()
                                ),
                                "Use matching numeric types on both sides.",
                            ))
                        }
                    }
                    BinOp::Eq | BinOp::Ne => {
                        if lt != rt {
                            return Err(diag(
                                e.span,
                                format!("cannot compare {} and {}", lt.name(), rt.name()),
                                "Compare values of the same type.",
                            ));
                        }
                        Ok(Type::Bool)
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if (lt == Type::Int && rt == Type::Int)
                            || (lt == Type::Float && rt == Type::Float)
                        {
                            Ok(Type::Bool)
                        } else {
                            Err(diag(
                                e.span,
                                format!(
                                    "comparison requires two ints or two floats, found {} and {}",
                                    lt.name(),
                                    rt.name()
                                ),
                                "Compare numbers of the same type.",
                            ))
                        }
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let name = match &callee.kind {
                    ExprKind::Var(n) => n.clone(),
                    _ => {
                        return Err(diag(
                            callee.span,
                            "only named functions can be called",
                            "Call a function by name, like `add(1, 2)`.",
                        ))
                    }
                };
                if name == "say" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'say' expects 1 argument, found {}", args.len()),
                            "Call it like `say(value)`.",
                        ));
                    }
                    self.check_expr(&args[0])?;
                    return Ok(Type::None);
                }
                let f = self.funcs.get(&name).cloned().ok_or_else(|| {
                    diag(
                        e.span,
                        format!("unknown function '{}'", name),
                        "Check the function name, or define it with `fun`.",
                    )
                })?;
                if args.len() != f.params.len() {
                    return Err(diag(
                        e.span,
                        format!(
                            "'{}' expects {} argument(s), found {}",
                            name,
                            f.params.len(),
                            args.len()
                        ),
                        "Check the function's parameter list.",
                    ));
                }
                for (i, arg) in args.iter().enumerate() {
                    let at = self.check_expr(arg)?;
                    let pt = Self::type_of_type_name(&f.params[i].1);
                    if at != pt {
                        return Err(diag(
                            arg.span,
                            format!(
                                "argument {} to '{}' has type {}, expected {}",
                                i + 1,
                                name,
                                at.name(),
                                pt.name()
                            ),
                            "Pass a value of the expected type.",
                        ));
                    }
                }
                Ok(f.ret
                    .map(|t| Self::type_of_type_name(&t))
                    .unwrap_or(Type::None))
            }
        }
    }
}

pub fn check(program: &Program) -> Result<(), Diagnostic> {
    let mut c = Checker::new(program);
    c.check_program()
}
