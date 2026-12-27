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

use parser::{BinOp, Expr, Function, Stmt, TypeName, UnaryOp};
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

#[derive(Debug)]
pub struct Diagnostic {
    pub message: String,
    pub line: usize,
    pub col: usize,
    pub help: String,
}

fn diag(message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        message: message.into(),
        line: 0,
        col: 0,
        help: "Fix the error and run 'kestrel check' again.".to_string(),
    }
}

struct Binding {
    ty: Type,
    mutable: bool,
}

/// Tracks the return-type expectation of the function currently being
/// checked (declared or inferred).
struct FnCtx {
    declared: Option<Type>,
    inferred: Option<Type>,
}

struct Checker {
    env: HashMap<String, Binding>,
    funcs: HashMap<String, Function>,
}

impl Checker {
    fn new(program: &parser::Program) -> Checker {
        let mut funcs = HashMap::new();
        for f in &program.functions {
            funcs.insert(f.name.clone(), f.clone());
        }
        Checker {
            env: HashMap::new(),
            funcs,
        }
    }

    fn type_of_type_name(t: &TypeName) -> Type {
        match t {
            TypeName::Int => Type::Int,
            TypeName::Float => Type::Float,
            TypeName::Bool => Type::Bool,
            TypeName::String => Type::String,
        }
    }

    fn check_program(&mut self) -> Result<(), Diagnostic> {
        let names: Vec<String> = self.funcs.keys().cloned().collect();
        for name in names {
            let f = self.funcs.get(&name).unwrap().clone();
            self.check_function(&f)?;
        }
        Ok(())
    }

    fn check_function(&mut self, f: &Function) -> Result<(), Diagnostic> {
        // Each function body sees its parameters in scope.
        self.env.clear();
        for (name, ty) in &f.params {
            let t = Self::type_of_type_name(ty);
            self.env.insert(
                name.clone(),
                Binding {
                    ty: t,
                    mutable: false,
                },
            );
        }
        let declared = f.ret.map(|t| Self::type_of_type_name(&t));
        let mut ctx = FnCtx {
            declared,
            inferred: None,
        };
        self.check_block(&f.body, &mut ctx)?;

        if let Some(rt) = declared {
            match ctx.inferred {
                Some(t) if t == rt => {}
                _ => {
                    return Err(diag(format!(
                        "function '{}' declares return type {} but has no matching return",
                        f.name,
                        rt.name()
                    )))
                }
            }
        }
        Ok(())
    }

    fn check_block(&mut self, stmts: &[Stmt], ctx: &mut FnCtx) -> Result<Option<Type>, Diagnostic> {
        let mut result: Option<Type> = None;
        for s in stmts {
            if let Some(t) = self.check_stmt(s, ctx)? {
                result = Some(t);
            }
        }
        Ok(result)
    }

    fn check_stmt(&mut self, s: &Stmt, ctx: &mut FnCtx) -> Result<Option<Type>, Diagnostic> {
        match s {
            Stmt::Let { name, expr } => {
                let t = self.check_expr(expr)?;
                if t == Type::None {
                    return Err(diag(format!(
                        "cannot bind the result of 'say' (which returns no value) to '{}'",
                        name
                    )));
                }
                if self.env.contains_key(name) {
                    return Err(diag(format!("variable '{}' is already declared", name)));
                }
                self.env.insert(
                    name.clone(),
                    Binding {
                        ty: t,
                        mutable: false,
                    },
                );
                Ok(Some(t))
            }
            Stmt::VarDecl { name, expr } => {
                let t = self.check_expr(expr)?;
                if t == Type::None {
                    return Err(diag(format!(
                        "cannot bind the result of 'say' (which returns no value) to '{}'",
                        name
                    )));
                }
                if self.env.contains_key(name) {
                    return Err(diag(format!("variable '{}' is already declared", name)));
                }
                self.env.insert(
                    name.clone(),
                    Binding {
                        ty: t,
                        mutable: true,
                    },
                );
                Ok(Some(t))
            }
            Stmt::Assign { name, expr } => {
                let binding = match self.env.get(name) {
                    Some(b) => b.ty,
                    None => {
                        return Err(diag(format!(
                            "assignment to undeclared variable '{}'",
                            name
                        )))
                    }
                };
                if !self.env.get(name).map(|b| b.mutable).unwrap_or(false) {
                    return Err(diag(format!(
                        "cannot assign to immutable variable '{}'",
                        name
                    )));
                }
                let t = self.check_expr(expr)?;
                if t != binding {
                    return Err(diag(format!(
                        "type mismatch: cannot assign {} to {} (variable '{}' is {})",
                        t.name(),
                        binding.name(),
                        name,
                        binding.name()
                    )));
                }
                Ok(Some(binding))
            }
            Stmt::ExprStmt { expr } => {
                self.check_expr(expr)?;
                Ok(None)
            }
            Stmt::If {
                cond,
                then,
                else_branch,
            } => {
                let ct = self.check_expr(cond)?;
                if ct != Type::Bool {
                    return Err(diag(format!(
                        "if condition must be bool, found {}",
                        ct.name()
                    )));
                }
                let then_r = self.check_block(then, ctx)?;
                if let Some(eb) = else_branch {
                    let else_r = self.check_block(eb, ctx)?;
                    match (then_r, else_r) {
                        (Some(t1), Some(t2)) => {
                            if t1 != t2 {
                                return Err(diag(format!(
                                    "if branches have different types: {} and {}",
                                    t1.name(),
                                    t2.name()
                                )));
                            }
                        }
                        (Some(_), None) | (None, Some(_)) => {}
                        (None, None) => {}
                    }
                }
                Ok(None)
            }
            Stmt::While { cond, body } => {
                let ct = self.check_expr(cond)?;
                if ct != Type::Bool {
                    return Err(diag(format!(
                        "while condition must be bool, found {}",
                        ct.name()
                    )));
                }
                self.check_block(body, ctx)?;
                Ok(None)
            }
            Stmt::Return { expr } => match expr {
                Some(e) => {
                    let t = self.check_expr(e)?;
                    match ctx.declared {
                        Some(rt) => {
                            if t != rt {
                                return Err(diag(format!(
                                    "function declares return type {} but returns {}",
                                    rt.name(),
                                    t.name()
                                )));
                            }
                            ctx.inferred = Some(t);
                        }
                        None => match ctx.inferred {
                            None => ctx.inferred = Some(t),
                            Some(prev) => {
                                if t != prev {
                                    return Err(diag(format!(
                                        "inconsistent return types: {} and {}",
                                        prev.name(),
                                        t.name()
                                    )));
                                }
                            }
                        },
                    }
                    Ok(Some(t))
                }
                None => {
                    if ctx.declared.is_some() {
                        return Err(diag(
                            "function declares a return type but has a 'return' without a value"
                                .to_string(),
                        ));
                    }
                    Ok(None)
                }
            },
        }
    }

    fn check_expr(&mut self, e: &Expr) -> Result<Type, Diagnostic> {
        match e {
            Expr::Int(_) => Ok(Type::Int),
            Expr::Float(_) => Ok(Type::Float),
            Expr::Str(_) => Ok(Type::String),
            Expr::Bool(_) => Ok(Type::Bool),
            Expr::Var(name) => match self.env.get(name) {
                Some(b) => Ok(b.ty),
                None => Err(diag(format!("undefined variable '{}'", name))),
            },
            Expr::Unary { op, operand } => {
                let t = self.check_expr(operand)?;
                match op {
                    UnaryOp::Neg => match t {
                        Type::Int | Type::Float => Ok(t),
                        other => Err(diag(format!(
                            "unary '-' requires int or float, found {}",
                            other.name()
                        ))),
                    },
                    UnaryOp::Not => match t {
                        Type::Bool => Ok(Type::Bool),
                        other => Err(diag(format!(
                            "unary '!' requires bool, found {}",
                            other.name()
                        ))),
                    },
                }
            }
            Expr::Binary { op, lhs, rhs } => {
                let tl = self.check_expr(lhs)?;
                let tr = self.check_expr(rhs)?;
                match op {
                    BinOp::Add => match (tl, tr) {
                        (Type::Int, Type::Int) => Ok(Type::Int),
                        (Type::Float, Type::Float) => Ok(Type::Float),
                        (Type::String, Type::String) => Ok(Type::String),
                        (t1, t2) => Err(diag(format!(
                            "operator '+' requires two ints, two floats or two strings, found {} and {}",
                            t1.name(),
                            t2.name()
                        ))),
                    },
                    BinOp::Sub | BinOp::Mul => match (tl, tr) {
                        (Type::Int, Type::Int) => Ok(Type::Int),
                        (Type::Float, Type::Float) => Ok(Type::Float),
                        (t1, t2) => Err(diag(format!(
                            "operator does not support {} and {}",
                            t1.name(),
                            t2.name()
                        ))),
                    },
                    BinOp::Div => match (tl, tr) {
                        (Type::Int, Type::Int) => Ok(Type::Float),
                        (Type::Float, Type::Float) => Ok(Type::Float),
                        (t1, t2) => Err(diag(format!(
                            "operator '/' requires two ints or two floats, found {} and {}",
                            t1.name(),
                            t2.name()
                        ))),
                    },
                    BinOp::Rem => match (tl, tr) {
                        (Type::Int, Type::Int) => Ok(Type::Int),
                        (t1, t2) => Err(diag(format!(
                            "operator '%' requires two ints, found {} and {}",
                            t1.name(),
                            t2.name()
                        ))),
                    },
                    BinOp::Eq | BinOp::Ne => {
                        if tl != tr {
                            return Err(diag(format!(
                                "operator requires operands of the same type, found {} and {}",
                                tl.name(),
                                tr.name()
                            )));
                        }
                        Ok(Type::Bool)
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if !matches!((tl, tr), (Type::Int, Type::Int) | (Type::Float, Type::Float)) {
                            return Err(diag(
                                "comparison requires two ints or two floats".to_string(),
                            ));
                        }
                        Ok(Type::Bool)
                    }
                }
            }
            Expr::Call { callee, args } => {
                // Built-in say(...)
                if let Expr::Var(name) = callee.as_ref() {
                    if name == "say" {
                        if args.len() != 1 {
                            return Err(diag(format!(
                                "say expects 1 argument, got {}",
                                args.len()
                            )));
                        }
                        self.check_expr(&args[0])?;
                        return Ok(Type::None);
                    }
                }
                let fname = match callee.as_ref() {
                    Expr::Var(n) => n.clone(),
                    _ => return Err(diag("only named functions can be called".to_string())),
                };
                let f = match self.funcs.get(&fname) {
                    Some(f) => f.clone(),
                    None => return Err(diag(format!("undefined function '{}'", fname))),
                };
                if args.len() != f.params.len() {
                    return Err(diag(format!(
                        "function '{}' expects {} argument(s), got {}",
                        fname,
                        f.params.len(),
                        args.len()
                    )));
                }
                for (arg, (pname, ptype)) in args.iter().zip(&f.params) {
                    let at = self.check_expr(arg)?;
                    let pt = Self::type_of_type_name(ptype);
                    if at != pt {
                        return Err(diag(format!(
                            "function '{}' expects parameter {} of type {}, found {}",
                            fname,
                            pname,
                            pt.name(),
                            at.name()
                        )));
                    }
                }
                match f.ret {
                    Some(rt) => Ok(Self::type_of_type_name(&rt)),
                    None => Ok(Type::None),
                }
            }
        }
    }
}

pub fn check(program: &parser::Program) -> Result<(), Vec<Diagnostic>> {
    // Pre-passes: duplicate functions, and 'main' must exist.
    let mut seen = std::collections::HashSet::new();
    for f in &program.functions {
        if !seen.insert(f.name.clone()) {
            return Err(vec![diag(format!("duplicate function '{}'", f.name))]);
        }
    }
    if !program.functions.iter().any(|f| f.name == "main") {
        return Err(vec![diag("missing function 'main'".to_string())]);
    }
    let mut checker = Checker::new(program);
    checker.check_program().map_err(|d| vec![d])
}
