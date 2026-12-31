//! Compact AST evaluator for running Krell code inside WebAssembly (Playground v3).
//!
//! Runs after `lexer::lex`, `parser::parse`, and `types::check`, supporting
//! structs, `impl` methods (structs & enums), `enum`/`match`, explicit errors
//! (`!`, `fail`, `try`, `or`, `catch`), arrays, maps, `map`/`filter`/`reduce`,
//! loops, recursion, and common string/math builtins with a step limit.

use parser::{BinOp, Expr, ExprKind, Function, MatchPattern, Program, Stmt, StmtKind, UnaryOp};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const MAX_STEPS: usize = 500_000;
const MAX_DEPTH: usize = 1_000;

#[derive(Clone)]
enum Val {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Enum {
        enum_name: String,
        variant: String,
    },
    Array(Rc<RefCell<Vec<Val>>>),
    Map(Rc<RefCell<Vec<(String, Val)>>>),
    Struct {
        name: String,
        fields: Rc<RefCell<HashMap<String, Val>>>,
    },
    Void,
}

impl Val {
    fn key_str(&self) -> String {
        match self {
            Val::Int(n) => n.to_string(),
            Val::Bool(b) => b.to_string(),
            Val::Str(s) => s.clone(),
            other => other.fmt_display(),
        }
    }

    fn fmt_display(&self) -> String {
        match self {
            Val::Int(n) => n.to_string(),
            Val::Float(f) => {
                let s = format!("{f}");
                if s.contains('.') || s.contains('e') || s.contains('E') || !f.is_finite() {
                    s
                } else {
                    format!("{s}.0")
                }
            }
            Val::Bool(b) => b.to_string(),
            Val::Str(s) => s.clone(),
            Val::Enum { enum_name, variant } => format!("{enum_name}.{variant}"),
            Val::Array(arr) => {
                let items: Vec<String> = arr.borrow().iter().map(|v| v.fmt_display()).collect();
                format!("[{}]", items.join(", "))
            }
            Val::Map(m) => {
                let items: Vec<String> = m
                    .borrow()
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.fmt_display()))
                    .collect();
                format!("{{{}}}", items.join(", "))
            }
            Val::Struct { name, fields } => {
                let mut keys: Vec<String> = fields.borrow().keys().cloned().collect();
                keys.sort();
                let b = fields.borrow();
                let parts: Vec<String> = keys
                    .iter()
                    .map(|k| format!("{k}: {}", b[k].fmt_display()))
                    .collect();
                format!("{name} {{ {} }}", parts.join(", "))
            }
            Val::Void => String::new(),
        }
    }

    fn eq_val(&self, other: &Val) -> bool {
        match (self, other) {
            (Val::Int(a), Val::Int(b)) => a == b,
            (Val::Float(a), Val::Float(b)) => a == b,
            (Val::Bool(a), Val::Bool(b)) => a == b,
            (Val::Str(a), Val::Str(b)) => a == b,
            (
                Val::Enum {
                    enum_name: ea,
                    variant: va,
                },
                Val::Enum {
                    enum_name: eb,
                    variant: vb,
                },
            ) => ea == eb && va == vb,
            _ => false,
        }
    }
}

enum Flow {
    None(Val),
    Return(Val),
    Fail(String),
    Break,
    Continue,
}

#[derive(Debug)]
pub struct EvalError {
    pub line: usize,
    pub col: usize,
    pub message: String,
    pub hint: String,
}

struct Env {
    scopes: Vec<HashMap<String, Val>>,
}

impl Env {
    fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
        }
    }
    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }
    fn pop(&mut self) {
        self.scopes.pop();
    }
    fn def(&mut self, name: String, val: Val) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, val);
        }
    }
    fn get(&self, name: &str) -> Option<Val> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        None
    }
    fn set(&mut self, name: &str, val: Val) {
        for s in self.scopes.iter_mut().rev() {
            if let Some(slot) = s.get_mut(name) {
                *slot = val;
                return;
            }
        }
    }
}

struct Vm<'a> {
    funcs: HashMap<String, &'a Function>,
    enums: HashMap<String, Vec<String>>,
    output: Vec<String>,
    steps: usize,
    depth: usize,
}

impl<'a> Vm<'a> {
    fn step(&mut self, line: usize, col: usize) -> Result<(), EvalError> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(EvalError {
                line,
                col,
                message: format!("browser step limit exceeded ({MAX_STEPS} steps)"),
                hint: "Shorten the loop or run this program locally with `krell run`.".to_string(),
            });
        }
        Ok(())
    }

    fn call_fn(
        &mut self,
        f: &Function,
        args: Vec<Val>,
        line: usize,
        col: usize,
    ) -> Result<Flow, EvalError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(EvalError {
                line,
                col,
                message: format!("maximum browser call depth ({MAX_DEPTH}) exceeded"),
                hint: "Run deeply recursive programs locally with `krell run`.".to_string(),
            });
        }
        let mut env = Env::new();
        for ((pname, _, _), v) in f.params.iter().zip(args) {
            env.def(pname.clone(), v);
        }
        let flow = self.eval_block(&f.body, &mut env);
        self.depth -= 1;
        match flow? {
            Flow::Return(v) => Ok(Flow::None(v)),
            Flow::Fail(msg) => Ok(Flow::Fail(msg)),
            _ => Ok(Flow::None(Val::Void)),
        }
    }

    fn call_cb(
        &mut self,
        cb: &Expr,
        args: Vec<Val>,
        env: &mut Env,
    ) -> Result<Result<Val, String>, EvalError> {
        match &cb.kind {
            ExprKind::Lambda { params, body, .. } => {
                let mut lenv = Env {
                    scopes: env.scopes.clone(),
                };
                lenv.push();
                for ((pname, _, _), v) in params.iter().zip(args) {
                    lenv.def(pname.clone(), v);
                }
                match self.eval_block(body, &mut lenv)? {
                    Flow::Return(v) | Flow::None(v) => Ok(Ok(v)),
                    Flow::Fail(msg) => Ok(Err(msg)),
                    _ => Ok(Ok(Val::Void)),
                }
            }
            ExprKind::Var(fn_name) => {
                let f = *self.funcs.get(fn_name).ok_or_else(|| EvalError {
                    line: cb.span.line,
                    col: cb.span.col,
                    message: format!("unknown function '{fn_name}'"),
                    hint: "Check the callback name.".to_string(),
                })?;
                let _ = env;
                match self.call_fn(f, args, cb.span.line, cb.span.col)? {
                    Flow::None(v) | Flow::Return(v) => Ok(Ok(v)),
                    Flow::Fail(msg) => Ok(Err(msg)),
                    _ => Ok(Ok(Val::Void)),
                }
            }
            _ => Err(EvalError {
                line: cb.span.line,
                col: cb.span.col,
                message: "invalid callback expression".to_string(),
                hint: "Pass a function name or `fun(...) { ... }`.".to_string(),
            }),
        }
    }

    fn eval_block(&mut self, stmts: &[Stmt], env: &mut Env) -> Result<Flow, EvalError> {
        env.push();
        for s in stmts {
            let flow = self.eval_stmt(s, env)?;
            if !matches!(flow, Flow::None(_)) {
                env.pop();
                return Ok(flow);
            }
        }
        env.pop();
        Ok(Flow::None(Val::Void))
    }

    fn eval_stmt(&mut self, s: &Stmt, env: &mut Env) -> Result<Flow, EvalError> {
        self.step(s.span.line, s.span.col)?;
        match &s.kind {
            StmtKind::Let { name, expr, .. } | StmtKind::VarDecl { name, expr, .. } => {
                match self.eval_expr(expr, env)? {
                    Flow::None(v) => {
                        env.def(name.clone(), v);
                        Ok(Flow::None(Val::Void))
                    }
                    other => Ok(other),
                }
            }
            StmtKind::Assign { name, expr } => match self.eval_expr(expr, env)? {
                Flow::None(v) => {
                    env.set(name, v);
                    Ok(Flow::None(Val::Void))
                }
                other => Ok(other),
            },
            StmtKind::AssignPath { target, expr } => {
                let rhs = match self.eval_expr(expr, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                match &target.kind {
                    ExprKind::Field { object, name } => {
                        if let Flow::None(Val::Struct { fields, .. }) =
                            self.eval_expr(object, env)?
                        {
                            fields.borrow_mut().insert(name.clone(), rhs);
                        }
                    }
                    ExprKind::Index { object, index } => {
                        let obj = match self.eval_expr(object, env)? {
                            Flow::None(v) => v,
                            other => return Ok(other),
                        };
                        let idx = match self.eval_expr(index, env)? {
                            Flow::None(v) => v,
                            other => return Ok(other),
                        };
                        match obj {
                            Val::Array(arr) => {
                                let Val::Int(i) = idx else {
                                    return Err(EvalError {
                                        line: index.span.line,
                                        col: index.span.col,
                                        message: "array index must be int".to_string(),
                                        hint: "Use an integer index.".to_string(),
                                    });
                                };
                                let mut b = arr.borrow_mut();
                                if i < 0 || (i as usize) >= b.len() {
                                    return Err(EvalError {
                                        line: s.span.line,
                                        col: s.span.col,
                                        message: format!(
                                            "index {i} is out of bounds for array of length {}",
                                            b.len()
                                        ),
                                        hint: "Keep index within 0..len(xs).".to_string(),
                                    });
                                }
                                b[i as usize] = rhs;
                            }
                            Val::Map(m) => {
                                let key = idx.key_str();
                                let mut b = m.borrow_mut();
                                if let Some((_, slot)) = b.iter_mut().find(|(k, _)| k == &key) {
                                    *slot = rhs;
                                } else {
                                    b.push((key, rhs));
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                Ok(Flow::None(Val::Void))
            }
            StmtKind::Return { expr } => {
                if let Some(e) = expr {
                    match self.eval_expr(e, env)? {
                        Flow::None(v) => Ok(Flow::Return(v)),
                        other => Ok(other),
                    }
                } else {
                    Ok(Flow::Return(Val::Void))
                }
            }
            StmtKind::Fail { expr } => match self.eval_expr(expr, env)? {
                Flow::None(v) => Ok(Flow::Fail(v.fmt_display())),
                other => Ok(other),
            },
            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                let cv = match self.eval_expr(cond, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                if matches!(cv, Val::Bool(true)) {
                    self.eval_block(then, env)
                } else if let Some(eb) = else_branch {
                    self.eval_block(eb, env)
                } else {
                    Ok(Flow::None(Val::Void))
                }
            }
            StmtKind::While { cond, body } => {
                loop {
                    self.step(s.span.line, s.span.col)?;
                    let cv = match self.eval_expr(cond, env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    if !matches!(cv, Val::Bool(true)) {
                        break;
                    }
                    match self.eval_block(body, env)? {
                        Flow::Break => break,
                        Flow::Continue | Flow::None(_) => {}
                        other => return Ok(other),
                    }
                }
                Ok(Flow::None(Val::Void))
            }
            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                let col = match self.eval_expr(iterable, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                let items: Vec<Val> = match col {
                    Val::Array(a) => a.borrow().clone(),
                    Val::Map(m) => m
                        .borrow()
                        .iter()
                        .map(|(k, _)| Val::Str(k.clone()))
                        .collect(),
                    _ => Vec::new(),
                };
                for item in items {
                    self.step(s.span.line, s.span.col)?;
                    env.push();
                    env.def(var_name.clone(), item);
                    let fl = self.eval_block(body, env)?;
                    env.pop();
                    match fl {
                        Flow::Break => break,
                        Flow::Continue | Flow::None(_) => {}
                        other => return Ok(other),
                    }
                }
                Ok(Flow::None(Val::Void))
            }
            StmtKind::Match { expr, arms } => {
                let sv = match self.eval_expr(expr, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                for arm in arms {
                    let hit = match &arm.pattern {
                        MatchPattern::Wildcard => true,
                        MatchPattern::Int(n) => matches!(sv, Val::Int(v) if v == *n),
                        MatchPattern::Str(st) => matches!(&sv, Val::Str(v) if v == st),
                        MatchPattern::Bool(b) => matches!(sv, Val::Bool(v) if v == *b),
                        MatchPattern::EnumVariant {
                            enum_name, variant, ..
                        } => {
                            matches!(&sv, Val::Enum { enum_name: e, variant: v } if e == enum_name && v == variant)
                        }
                    };
                    if hit {
                        return self.eval_block(&arm.body, env);
                    }
                }
                Ok(Flow::None(Val::Void))
            }
            StmtKind::ExprStmt { expr } => match self.eval_expr(expr, env)? {
                Flow::None(_) => Ok(Flow::None(Val::Void)),
                other => Ok(other),
            },
        }
    }

    fn eval_fallible(
        &mut self,
        expr: &Expr,
        env: &mut Env,
    ) -> Result<Result<Val, String>, EvalError> {
        if let ExprKind::Index { object, index } = &expr.kind {
            let obj = match self.eval_expr(object, env)? {
                Flow::None(v) => v,
                Flow::Fail(m) => return Ok(Err(m)),
                _ => Val::Void,
            };
            let idx = match self.eval_expr(index, env)? {
                Flow::None(v) => v,
                Flow::Fail(m) => return Ok(Err(m)),
                _ => Val::Void,
            };
            if let Val::Map(m) = obj {
                let key = idx.key_str();
                if let Some((_, v)) = m.borrow().iter().find(|(k, _)| k == &key) {
                    return Ok(Ok(v.clone()));
                }
                return Ok(Err(format!("key '{key}' not found in map")));
            }
        }
        match self.eval_expr(expr, env)? {
            Flow::None(v) => Ok(Ok(v)),
            Flow::Fail(m) => Ok(Err(m)),
            _ => Ok(Ok(Val::Void)),
        }
    }

    fn eval_expr(&mut self, e: &Expr, env: &mut Env) -> Result<Flow, EvalError> {
        self.step(e.span.line, e.span.col)?;
        match &e.kind {
            ExprKind::Int(n) => Ok(Flow::None(Val::Int(*n))),
            ExprKind::Float(f) => Ok(Flow::None(Val::Float(*f))),
            ExprKind::Str(s) => Ok(Flow::None(Val::Str(s.clone()))),
            ExprKind::Bool(b) => Ok(Flow::None(Val::Bool(*b))),
            ExprKind::Var(name) => Ok(Flow::None(env.get(name).unwrap_or(Val::Void))),
            ExprKind::StructLit { name, fields } => {
                let mut map = HashMap::new();
                for (fname, fexpr, _) in fields {
                    let v = match self.eval_expr(fexpr, env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    map.insert(fname.clone(), v);
                }
                Ok(Flow::None(Val::Struct {
                    name: name.clone(),
                    fields: Rc::new(RefCell::new(map)),
                }))
            }
            ExprKind::ArrayLit { elements } => {
                let mut items = Vec::with_capacity(elements.len());
                for el in elements {
                    match self.eval_expr(el, env)? {
                        Flow::None(v) => items.push(v),
                        other => return Ok(other),
                    }
                }
                Ok(Flow::None(Val::Array(Rc::new(RefCell::new(items)))))
            }
            ExprKind::MapLit { entries } => {
                let mut items = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let kv = match self.eval_expr(k, env)? {
                        Flow::None(v) => v.key_str(),
                        other => return Ok(other),
                    };
                    let vv = match self.eval_expr(v, env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    if let Some((_, slot)) = items.iter_mut().find(|(ek, _)| ek == &kv) {
                        *slot = vv;
                    } else {
                        items.push((kv, vv));
                    }
                }
                Ok(Flow::None(Val::Map(Rc::new(RefCell::new(items)))))
            }
            ExprKind::Field { object, name } => {
                if let ExprKind::Var(enum_name) = &object.kind {
                    if let Some(vars) = self.enums.get(enum_name) {
                        if vars.contains(name) {
                            return Ok(Flow::None(Val::Enum {
                                enum_name: enum_name.clone(),
                                variant: name.clone(),
                            }));
                        }
                    }
                }
                match self.eval_expr(object, env)? {
                    Flow::None(Val::Struct { fields, .. }) => Ok(Flow::None(
                        fields.borrow().get(name).cloned().unwrap_or(Val::Void),
                    )),
                    other => Ok(other),
                }
            }
            ExprKind::Index { object, index } => {
                let obj = match self.eval_expr(object, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                let idx = match self.eval_expr(index, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                match obj {
                    Val::Array(arr) => {
                        let Val::Int(i) = idx else {
                            return Ok(Flow::Fail("array index must be int".to_string()));
                        };
                        let b = arr.borrow();
                        if i < 0 || (i as usize) >= b.len() {
                            return Err(EvalError {
                                line: e.span.line,
                                col: e.span.col,
                                message: format!(
                                    "index {i} is out of bounds for array of length {}",
                                    b.len()
                                ),
                                hint: "Keep index within 0..len(xs).".to_string(),
                            });
                        }
                        Ok(Flow::None(b[i as usize].clone()))
                    }
                    Val::Map(m) => {
                        let key = idx.key_str();
                        if let Some((_, v)) = m.borrow().iter().find(|(k, _)| k == &key) {
                            Ok(Flow::None(v.clone()))
                        } else {
                            Ok(Flow::Fail(format!("key '{key}' not found in map")))
                        }
                    }
                    _ => Ok(Flow::None(Val::Void)),
                }
            }
            ExprKind::Unary { op, operand } => {
                let v = match self.eval_expr(operand, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                match (op, v) {
                    (UnaryOp::Neg, Val::Int(n)) => Ok(Flow::None(Val::Int(n.wrapping_neg()))),
                    (UnaryOp::Neg, Val::Float(f)) => Ok(Flow::None(Val::Float(-f))),
                    (UnaryOp::Not, Val::Bool(b)) => Ok(Flow::None(Val::Bool(!b))),
                    _ => Ok(Flow::None(Val::Void)),
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if matches!(op, BinOp::And) {
                    let l = match self.eval_expr(lhs, env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    if !matches!(l, Val::Bool(true)) {
                        return Ok(Flow::None(Val::Bool(false)));
                    }
                    return self.eval_expr(rhs, env);
                }
                if matches!(op, BinOp::Or) {
                    let l = match self.eval_expr(lhs, env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    if matches!(l, Val::Bool(true)) {
                        return Ok(Flow::None(Val::Bool(true)));
                    }
                    return self.eval_expr(rhs, env);
                }
                let l = match self.eval_expr(lhs, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                let r = match self.eval_expr(rhs, env)? {
                    Flow::None(v) => v,
                    other => return Ok(other),
                };
                let out = match (op, l, r) {
                    (BinOp::Add, Val::Int(a), Val::Int(b)) => {
                        a.checked_add(b).map(Val::Int).ok_or_else(|| EvalError {
                            line: e.span.line,
                            col: e.span.col,
                            message: "integer overflow".to_string(),
                            hint: "Use smaller integer values.".to_string(),
                        })?
                    }
                    (BinOp::Sub, Val::Int(a), Val::Int(b)) => {
                        a.checked_sub(b).map(Val::Int).ok_or_else(|| EvalError {
                            line: e.span.line,
                            col: e.span.col,
                            message: "integer overflow".to_string(),
                            hint: "Use smaller integer values.".to_string(),
                        })?
                    }
                    (BinOp::Mul, Val::Int(a), Val::Int(b)) => {
                        a.checked_mul(b).map(Val::Int).ok_or_else(|| EvalError {
                            line: e.span.line,
                            col: e.span.col,
                            message: "integer overflow".to_string(),
                            hint: "Use smaller integer values.".to_string(),
                        })?
                    }
                    (BinOp::Div, Val::Int(a), Val::Int(b)) => {
                        if b == 0 {
                            return Err(EvalError {
                                line: e.span.line,
                                col: e.span.col,
                                message: "division by zero is not allowed".to_string(),
                                hint: "Check that the divisor is not 0.".to_string(),
                            });
                        }
                        Val::Int(a.checked_div(b).ok_or_else(|| EvalError {
                            line: e.span.line,
                            col: e.span.col,
                            message: "integer overflow".to_string(),
                            hint: "Avoid i64::MIN / -1.".to_string(),
                        })?)
                    }
                    (BinOp::Rem, Val::Int(a), Val::Int(b)) => {
                        if b == 0 {
                            return Err(EvalError {
                                line: e.span.line,
                                col: e.span.col,
                                message: "division by zero is not allowed".to_string(),
                                hint: "Check that the divisor is not 0.".to_string(),
                            });
                        }
                        Val::Int(a.checked_rem(b).unwrap_or(0))
                    }
                    (BinOp::Add, Val::Float(a), Val::Float(b)) => Val::Float(a + b),
                    (BinOp::Sub, Val::Float(a), Val::Float(b)) => Val::Float(a - b),
                    (BinOp::Mul, Val::Float(a), Val::Float(b)) => Val::Float(a * b),
                    (BinOp::Div, Val::Float(a), Val::Float(b)) => {
                        if b == 0.0 {
                            return Err(EvalError {
                                line: e.span.line,
                                col: e.span.col,
                                message: "division by zero is not allowed".to_string(),
                                hint: "Check that the divisor is not 0.0.".to_string(),
                            });
                        }
                        Val::Float(a / b)
                    }
                    (BinOp::Add, Val::Str(a), Val::Str(b)) => Val::Str(a + &b),
                    (BinOp::Eq, a, b) => Val::Bool(a.eq_val(&b)),
                    (BinOp::Ne, a, b) => Val::Bool(!a.eq_val(&b)),
                    (BinOp::Lt, Val::Int(a), Val::Int(b)) => Val::Bool(a < b),
                    (BinOp::Le, Val::Int(a), Val::Int(b)) => Val::Bool(a <= b),
                    (BinOp::Gt, Val::Int(a), Val::Int(b)) => Val::Bool(a > b),
                    (BinOp::Ge, Val::Int(a), Val::Int(b)) => Val::Bool(a >= b),
                    (BinOp::Lt, Val::Float(a), Val::Float(b)) => Val::Bool(a < b),
                    (BinOp::Le, Val::Float(a), Val::Float(b)) => Val::Bool(a <= b),
                    (BinOp::Gt, Val::Float(a), Val::Float(b)) => Val::Bool(a > b),
                    (BinOp::Ge, Val::Float(a), Val::Float(b)) => Val::Bool(a >= b),
                    _ => Val::Void,
                };
                Ok(Flow::None(out))
            }
            ExprKind::Try { expr } => match self.eval_fallible(expr, env)? {
                Ok(v) => Ok(Flow::None(v)),
                Err(msg) => Ok(Flow::Fail(msg)),
            },
            ExprKind::Or { expr, fallback } => match self.eval_fallible(expr, env)? {
                Ok(v) => Ok(Flow::None(v)),
                Err(_) => self.eval_expr(fallback, env),
            },
            ExprKind::Catch {
                expr,
                err_name,
                body,
                ..
            } => match self.eval_fallible(expr, env)? {
                Ok(v) => Ok(Flow::None(v)),
                Err(msg) => {
                    env.push();
                    env.def(err_name.clone(), Val::Str(msg));
                    let fl = self.eval_block(body, env)?;
                    env.pop();
                    match fl {
                        Flow::None(_) => Ok(Flow::None(Val::Void)),
                        other => Ok(other),
                    }
                }
            },
            ExprKind::Call { callee, args } => {
                if let ExprKind::Field {
                    object,
                    name: method_name,
                } = &callee.kind
                {
                    let recv = match self.eval_expr(object, env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    let prefix = match &recv {
                        Val::Struct { name, .. } => name.clone(),
                        Val::Enum { enum_name, .. } => enum_name.clone(),
                        _ => {
                            return Err(EvalError {
                                line: callee.span.line,
                                col: callee.span.col,
                                message: format!("cannot call method '{method_name}' here"),
                                hint: "Methods require a struct or enum receiver.".to_string(),
                            })
                        }
                    };
                    let mangled = format!("{prefix}__{method_name}");
                    let f = *self.funcs.get(&mangled).ok_or_else(|| EvalError {
                        line: callee.span.line,
                        col: callee.span.col,
                        message: format!("unknown method '{prefix}.{method_name}'"),
                        hint: format!("Define it inside `impl {prefix} {{ ... }}`."),
                    })?;
                    let mut vals = Vec::with_capacity(args.len() + 1);
                    vals.push(recv);
                    for a in args {
                        match self.eval_expr(a, env)? {
                            Flow::None(v) => vals.push(v),
                            other => return Ok(other),
                        }
                    }
                    return self.call_fn(f, vals, e.span.line, e.span.col);
                }

                let ExprKind::Var(name) = &callee.kind else {
                    return Ok(Flow::None(Val::Void));
                };

                if name == "map" && args.len() == 2 {
                    let arr = match self.eval_expr(&args[0], env)? {
                        Flow::None(Val::Array(a)) => a.borrow().clone(),
                        other => return Ok(other),
                    };
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        match self.call_cb(&args[1], vec![item], env)? {
                            Ok(v) => out.push(v),
                            Err(msg) => return Ok(Flow::Fail(msg)),
                        }
                    }
                    return Ok(Flow::None(Val::Array(Rc::new(RefCell::new(out)))));
                }
                if name == "filter" && args.len() == 2 {
                    let arr = match self.eval_expr(&args[0], env)? {
                        Flow::None(Val::Array(a)) => a.borrow().clone(),
                        other => return Ok(other),
                    };
                    let mut out = Vec::new();
                    for item in arr {
                        match self.call_cb(&args[1], vec![item.clone()], env)? {
                            Ok(Val::Bool(true)) => out.push(item),
                            Ok(_) => {}
                            Err(msg) => return Ok(Flow::Fail(msg)),
                        }
                    }
                    return Ok(Flow::None(Val::Array(Rc::new(RefCell::new(out)))));
                }
                if name == "reduce" && args.len() == 3 {
                    let arr = match self.eval_expr(&args[0], env)? {
                        Flow::None(Val::Array(a)) => a.borrow().clone(),
                        other => return Ok(other),
                    };
                    let mut acc = match self.eval_expr(&args[1], env)? {
                        Flow::None(v) => v,
                        other => return Ok(other),
                    };
                    for item in arr {
                        match self.call_cb(&args[2], vec![acc, item], env)? {
                            Ok(v) => acc = v,
                            Err(msg) => return Ok(Flow::Fail(msg)),
                        }
                    }
                    return Ok(Flow::None(acc));
                }

                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    match self.eval_expr(a, env)? {
                        Flow::None(v) => vals.push(v),
                        other => return Ok(other),
                    }
                }
                match name.as_str() {
                    "say" => {
                        if let Some(v) = vals.first() {
                            self.output.push(v.fmt_display());
                        }
                        Ok(Flow::None(Val::Void))
                    }
                    "str" => Ok(Flow::None(Val::Str(
                        vals.first().map(|v| v.fmt_display()).unwrap_or_default(),
                    ))),
                    "len" => Ok(Flow::None(Val::Int(match vals.first() {
                        Some(Val::Array(a)) => a.borrow().len() as i64,
                        Some(Val::Map(m)) => m.borrow().len() as i64,
                        Some(Val::Str(s)) => s.chars().count() as i64,
                        _ => 0,
                    }))),
                    "push" => {
                        if let (Some(Val::Array(a)), Some(v)) = (vals.first(), vals.get(1)) {
                            a.borrow_mut().push(v.clone());
                        }
                        Ok(Flow::None(Val::Void))
                    }
                    "pop" => {
                        if let Some(Val::Array(a)) = vals.first() {
                            if let Some(v) = a.borrow_mut().pop() {
                                return Ok(Flow::None(v));
                            }
                        }
                        Err(EvalError {
                            line: e.span.line,
                            col: e.span.col,
                            message: "cannot pop from empty array".to_string(),
                            hint: "Check `len(xs) > 0` before calling `pop(xs)`.".to_string(),
                        })
                    }
                    "has" => {
                        if let (Some(Val::Map(m)), Some(k)) = (vals.first(), vals.get(1)) {
                            let key = k.key_str();
                            return Ok(Flow::None(Val::Bool(
                                m.borrow().iter().any(|(ek, _)| ek == &key),
                            )));
                        }
                        Ok(Flow::None(Val::Bool(false)))
                    }
                    "keys" => {
                        if let Some(Val::Map(m)) = vals.first() {
                            let ks = m
                                .borrow()
                                .iter()
                                .map(|(k, _)| Val::Str(k.clone()))
                                .collect();
                            return Ok(Flow::None(Val::Array(Rc::new(RefCell::new(ks)))));
                        }
                        Ok(Flow::None(Val::Array(Rc::new(RefCell::new(Vec::new())))))
                    }
                    "abs" => Ok(Flow::None(match vals.first() {
                        Some(Val::Int(n)) => Val::Int(n.abs()),
                        Some(Val::Float(f)) => Val::Float(f.abs()),
                        _ => Val::Int(0),
                    })),
                    "trim" => Ok(Flow::None(Val::Str(match vals.first() {
                        Some(Val::Str(s)) => s.trim().to_string(),
                        _ => String::new(),
                    }))),
                    "to_upper" => Ok(Flow::None(Val::Str(match vals.first() {
                        Some(Val::Str(s)) => s.to_uppercase(),
                        _ => String::new(),
                    }))),
                    "to_lower" => Ok(Flow::None(Val::Str(match vals.first() {
                        Some(Val::Str(s)) => s.to_lowercase(),
                        _ => String::new(),
                    }))),
                    "contains" => Ok(Flow::None(Val::Bool(match (vals.first(), vals.get(1)) {
                        (Some(Val::Str(h)), Some(Val::Str(n))) => h.contains(n.as_str()),
                        _ => false,
                    }))),
                    _ => {
                        let Some(&f) = self.funcs.get(name) else {
                            return Err(EvalError {
                                line: e.span.line,
                                col: e.span.col,
                                message: format!("builtin '{name}' is only available in native Krell builds"),
                                hint: "Download Krell or run `cargo install krell-cli` for file I/O, JSON, HTTP, and threads.".to_string(),
                            });
                        };
                        self.call_fn(f, vals, e.span.line, e.span.col)
                    }
                }
            }
            ExprKind::Lambda { .. } => Ok(Flow::None(Val::Void)),
        }
    }
}

/// Evaluate a type-checked Krell program and return captured `say()` output lines.
pub fn run_program(program: &Program) -> Result<String, EvalError> {
    let mut funcs = HashMap::new();
    for f in &program.functions {
        funcs.insert(f.name.clone(), f);
    }
    let mut enums = HashMap::new();
    for ed in &program.enums {
        enums.insert(
            ed.name.clone(),
            ed.variants.iter().map(|v| v.name.clone()).collect(),
        );
    }
    let main_fn = *funcs.get("main").ok_or_else(|| EvalError {
        line: 1,
        col: 1,
        message: "missing 'fun main()'".to_string(),
        hint: "Add `fun main() { ... }`.".to_string(),
    })?;
    let mut vm = Vm {
        funcs,
        enums,
        output: Vec::new(),
        steps: 0,
        depth: 0,
    };
    match vm.call_fn(main_fn, Vec::new(), 1, 1)? {
        Flow::Fail(msg) => Err(EvalError {
            line: 1,
            col: 1,
            message: format!("unhandled error: {msg}"),
            hint: "Handle it with `try`, `or`, or `catch`.".to_string(),
        }),
        _ => Ok(vm.output.join("\n")),
    }
}
