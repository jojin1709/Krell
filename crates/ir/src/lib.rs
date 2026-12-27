//! Kestrel IR.
//!
//! A small stack-machine IR lowered from the typed AST. The IR is intentionally
//! simple: the type checker has already validated the program, so codegen and
//! the runtime can rely on the instruction shapes being well-typed.

use parser::{
    BinOp, Expr, ExprKind, Function as AstFunction, Program as AstProgram, Stmt, StmtKind, UnaryOp,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValType {
    Int,
    Float,
    Bool,
    Str,
    Void,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Instr {
    PushInt(i64),
    PushFloat(f64),
    PushBool(bool),
    PushStr(usize),
    BinOp(BinOp),
    Concat,
    Neg,
    Not,
    Call {
        func: String,
        nargs: usize,
    },
    Jump(usize),
    JumpIfFalse(usize),
    SetVar(usize),
    GetVar(usize),
    /// Pop one value and discard it (used for expression statements).
    Pop,
    /// Return from the current function. If the function returns a value,
    /// the value must already be on the stack (and will be consumed by codegen).
    Return,
    /// Return with no value.
    ReturnVoid,
}

#[derive(Debug, Clone)]
pub struct FunctionInstr {
    pub name: String,
    pub params: Vec<usize>,
    pub param_types: Vec<ValType>,
    pub ret: ValType,
    pub instrs: Vec<Instr>,
    pub nlocals: usize,
    pub local_types: Vec<ValType>,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub string_table: Vec<String>,
    pub functions: Vec<FunctionInstr>,
}

// ValType is public (see above).

struct Lowerer {
    string_table: Vec<String>,
    string_index: HashMap<String, usize>,
    scopes: Vec<HashMap<String, usize>>,
    known_strings: HashMap<String, Option<usize>>,
    types: HashMap<String, ValType>,
    func_ret: HashMap<String, ValType>,
    func_param_types: HashMap<String, Vec<ValType>>,
    next_slot: usize,
    instrs: Vec<Instr>,
    local_types: Vec<ValType>,
}

impl Lowerer {
    fn new() -> Self {
        Self {
            string_table: Vec::new(),
            string_index: HashMap::new(),
            scopes: vec![HashMap::new()],
            known_strings: HashMap::new(),
            types: HashMap::new(),
            func_ret: HashMap::new(),
            func_param_types: HashMap::new(),
            next_slot: 0,
            instrs: Vec::new(),
            local_types: Vec::new(),
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
    }
    fn declare_name(&mut self, name: String, slot: usize) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name, slot);
        }
    }
    fn lookup_name(&self, name: &str) -> Option<usize> {
        for s in self.scopes.iter().rev() {
            if let Some(&v) = s.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn intern(&mut self, s: &str) -> usize {
        if let Some(&idx) = self.string_index.get(s) {
            return idx;
        }
        let idx = self.string_table.len();
        self.string_table.push(s.to_string());
        self.string_index.insert(s.to_string(), idx);
        idx
    }

    fn fresh_slot(&mut self, ty: ValType) -> usize {
        let s = self.next_slot;
        self.next_slot += 1;
        if self.local_types.len() <= s {
            self.local_types.resize(s + 1, ValType::Int);
        }
        self.local_types[s] = ty;
        s
    }

    fn emit(&mut self, instr: Instr) {
        self.instrs.push(instr);
    }

    fn current(&self) -> usize {
        self.instrs.len()
    }

    fn patch(&mut self, idx: usize, target: usize) {
        match &mut self.instrs[idx] {
            Instr::Jump(t) | Instr::JumpIfFalse(t) => *t = target,
            _ => {}
        }
    }

    fn lower_program(mut self, program: &AstProgram) -> Result<Program, String> {
        for f in &program.functions {
            let ret = match f.ret.as_ref() {
                Some(parser::TypeName::Int) => ValType::Int,
                Some(parser::TypeName::Float) => ValType::Float,
                Some(parser::TypeName::Bool) => ValType::Bool,
                Some(parser::TypeName::String) => ValType::Str,
                Some(parser::TypeName::Named(_)) | Some(parser::TypeName::Array(_)) => {
                    return Err("structs and arrays are not supported in IR yet".to_string());
                }
                None => ValType::Void,
            };
            self.func_ret.insert(f.name.clone(), ret);
            let mut pts = Vec::new();
            for (_, ty, _) in &f.params {
                pts.push(match ty {
                    parser::TypeName::Int => ValType::Int,
                    parser::TypeName::Float => ValType::Float,
                    parser::TypeName::Bool => ValType::Bool,
                    parser::TypeName::String => ValType::Str,
                    parser::TypeName::Named(_) | parser::TypeName::Array(_) => {
                        return Err("structs and arrays are not supported in IR yet".to_string());
                    }
                });
            }
            self.func_param_types.insert(f.name.clone(), pts);
        }
        self.func_ret.insert("say".to_string(), ValType::Void);
        self.func_param_types
            .insert("say".to_string(), vec![ValType::Str]); // placeholder; say accepts any

        let mut functions = Vec::new();
        for f in &program.functions {
            let func = self.lower_function(f)?;
            functions.push(func);
        }
        Ok(Program {
            string_table: self.string_table,
            functions,
        })
    }

    fn lower_function(&mut self, f: &AstFunction) -> Result<FunctionInstr, String> {
        self.scopes.clear();
        self.scopes.push(HashMap::new());
        self.known_strings.clear();
        self.types.clear();
        self.instrs.clear();
        self.next_slot = 0;
        self.local_types.clear();

        let mut params = Vec::new();
        let mut param_types = Vec::new();
        for (name, ty, _sp) in &f.params {
            let vt = match ty {
                parser::TypeName::Int => ValType::Int,
                parser::TypeName::Float => ValType::Float,
                parser::TypeName::Bool => ValType::Bool,
                parser::TypeName::String => ValType::Str,
                parser::TypeName::Named(_) | parser::TypeName::Array(_) => {
                    return Err("structs and arrays are not supported in IR yet".to_string());
                }
            };
            let slot = self.fresh_slot(vt);
            self.declare_name(name.clone(), slot);
            self.known_strings.insert(name.clone(), None);
            self.types.insert(name.clone(), vt);
            params.push(slot);
            param_types.push(vt);
        }

        self.push_scope();
        for s in &f.body {
            self.lower_stmt(s)?;
        }
        self.pop_scope();

        let ret = self.func_ret.get(&f.name).copied().unwrap_or(ValType::Void);
        let ends_with_return = matches!(
            self.instrs.last(),
            Some(Instr::Return) | Some(Instr::ReturnVoid)
        );
        if !ends_with_return {
            if ret != ValType::Void {
                match ret {
                    ValType::Int => self.emit(Instr::PushInt(0)),
                    ValType::Float => self.emit(Instr::PushFloat(0.0)),
                    ValType::Bool => self.emit(Instr::PushBool(false)),
                    ValType::Str => {
                        let idx = self.intern("");
                        self.emit(Instr::PushStr(idx));
                    }
                    ValType::Void => {}
                }
                self.emit(Instr::Return);
            } else {
                self.emit(Instr::ReturnVoid);
            }
        }

        Ok(FunctionInstr {
            name: f.name.clone(),
            params,
            param_types,
            ret,
            instrs: self.instrs.clone(),
            nlocals: self.next_slot,
            local_types: self.local_types.clone(),
        })
    }

    fn lower_stmt(&mut self, s: &Stmt) -> Result<(), String> {
        match &s.kind {
            StmtKind::Let { name, expr, .. } | StmtKind::VarDecl { name, expr, .. } => {
                let (known, ty) = self.lower_expr(expr)?;
                let slot = if let Some(existing) = self.lookup_name(name) {
                    existing
                } else {
                    let vt = ty.unwrap_or(ValType::Int);
                    let slot = self.fresh_slot(vt);
                    self.declare_name(name.clone(), slot);
                    slot
                };
                self.emit(Instr::SetVar(slot));
                self.known_strings.insert(name.clone(), known);
                if let Some(t) = ty {
                    self.types.insert(name.clone(), t);
                }
                Ok(())
            }
            StmtKind::Assign { name, expr } => {
                let (known, ty) = self.lower_expr(expr)?;
                let slot = self
                    .lookup_name(name)
                    .ok_or_else(|| format!("internal error: unknown variable '{}'", name))?;
                self.emit(Instr::SetVar(slot));
                self.known_strings.insert(name.clone(), known);
                if let Some(t) = ty {
                    self.types.insert(name.clone(), t);
                }
                Ok(())
            }
            StmtKind::ExprStmt { expr } => {
                let (_known, ty) = self.lower_expr(expr)?;
                // Pop only if expression produced a value (void calls produce nothing).
                if ty != Some(ValType::Void) {
                    self.emit(Instr::Pop);
                }
                Ok(())
            }
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                self.lower_expr(cond)?;
                let jump_to_else = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                self.push_scope();
                for st in then {
                    self.lower_stmt(st)?;
                }
                self.pop_scope();
                if let Some(else_stmts) = else_branch {
                    let jump_to_end = self.current();
                    self.emit(Instr::Jump(usize::MAX));
                    let else_target = self.current();
                    self.patch(jump_to_else, else_target);
                    self.push_scope();
                    for st in else_stmts {
                        self.lower_stmt(st)?;
                    }
                    self.pop_scope();
                    let end = self.current();
                    self.patch(jump_to_end, end);
                } else {
                    let end = self.current();
                    self.patch(jump_to_else, end);
                }
                self.invalidate_known();
                Ok(())
            }
            StmtKind::While { cond, body } => {
                let start = self.current();
                self.lower_expr(cond)?;
                let jump_out = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                self.push_scope();
                for st in body {
                    self.lower_stmt(st)?;
                }
                self.pop_scope();
                self.emit(Instr::Jump(start));
                let end = self.current();
                self.patch(jump_out, end);
                self.invalidate_known();
                Ok(())
            }
            StmtKind::AssignPath { .. } | StmtKind::ForIn { .. } => {
                Err("structs and arrays are not supported in IR yet".to_string())
            }
            StmtKind::Return { expr } => {
                if let Some(e) = expr {
                    self.lower_expr(e)?;
                    self.emit(Instr::Return);
                } else {
                    self.emit(Instr::ReturnVoid);
                }
                Ok(())
            }
        }
    }

    /// Lower an expression, leaving its value on the stack.
    /// Returns (known_string_index, value_type).
    fn lower_expr(&mut self, e: &Expr) -> Result<(Option<usize>, Option<ValType>), String> {
        match &e.kind {
            ExprKind::Int(v) => {
                self.emit(Instr::PushInt(*v));
                Ok((None, Some(ValType::Int)))
            }
            ExprKind::Float(v) => {
                self.emit(Instr::PushFloat(*v));
                Ok((None, Some(ValType::Float)))
            }
            ExprKind::Bool(v) => {
                self.emit(Instr::PushBool(*v));
                Ok((None, Some(ValType::Bool)))
            }
            ExprKind::Str(s) => {
                let idx = self.intern(s);
                self.emit(Instr::PushStr(idx));
                Ok((Some(idx), Some(ValType::Str)))
            }
            ExprKind::Var(name) => {
                let slot = self
                    .lookup_name(name)
                    .ok_or_else(|| format!("internal error: unknown variable '{}'", name))?;
                self.emit(Instr::GetVar(slot));
                let known = self.known_strings.get(name).cloned().flatten();
                let ty = self.types.get(name).copied();
                Ok((known, ty))
            }
            ExprKind::Unary { op, operand } => {
                let (_k, ty) = self.lower_expr(operand)?;
                match op {
                    UnaryOp::Neg => self.emit(Instr::Neg),
                    UnaryOp::Not => self.emit(Instr::Not),
                }
                Ok((None, ty))
            }
            ExprKind::Binary { op, lhs, rhs } => {
                // String concat folding when both sides are known.
                if *op == BinOp::Add {
                    let left_known = self.expr_known_string(lhs);
                    let right_known = self.expr_known_string(rhs);
                    if let (Some(lk), Some(rk)) = (left_known, right_known) {
                        let joined = format!("{}{}", lk, rk);
                        let idx = self.intern(&joined);
                        self.emit(Instr::PushStr(idx));
                        return Ok((Some(idx), Some(ValType::Str)));
                    }
                }

                let (_lk, lty) = self.lower_expr(lhs)?;
                let (rk, _rty) = self.lower_expr(rhs)?;

                let is_string = lty == Some(ValType::Str)
                    || self.is_string_expr(lhs)
                    || self.is_string_expr(rhs);
                if *op == BinOp::Add && is_string {
                    self.emit(Instr::Concat);
                    // result is a string, but not a known constant (unless folded above)
                    let _ = rk;
                    return Ok((None, Some(ValType::Str)));
                }

                self.emit(Instr::BinOp(*op));
                let out_ty = match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => lty,
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        Some(ValType::Bool)
                    }
                };
                Ok((None, out_ty))
            }
            ExprKind::StructLit { .. }
            | ExprKind::ArrayLit { .. }
            | ExprKind::Field { .. }
            | ExprKind::Index { .. } => {
                Err("structs and arrays are not supported in IR yet".to_string())
            }
            ExprKind::Call { callee, args } => {
                let name = match &callee.kind {
                    ExprKind::Var(n) => n.clone(),
                    _ => return Err("internal error: non-name call".to_string()),
                };
                for a in args {
                    self.lower_expr(a)?;
                }
                self.emit(Instr::Call {
                    func: name.clone(),
                    nargs: args.len(),
                });
                let ret = self.func_ret.get(&name).copied().unwrap_or(ValType::Void);
                Ok((None, Some(ret)))
            }
        }
    }

    fn expr_known_string(&self, e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Str(s) => Some(s.clone()),
            ExprKind::Var(name) => {
                let idx = self.known_strings.get(name).cloned().flatten()?;
                self.string_table.get(idx).cloned()
            }
            ExprKind::Binary { op, lhs, rhs } if *op == BinOp::Add => {
                let l = self.expr_known_string(lhs)?;
                let r = self.expr_known_string(rhs)?;
                Some(format!("{}{}", l, r))
            }
            _ => None,
        }
    }

    fn is_string_expr(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Str(_) => true,
            ExprKind::Var(name) => self.known_strings.get(name).cloned().flatten().is_some(),
            ExprKind::Binary { op, lhs, rhs } if *op == BinOp::Add => {
                self.is_string_expr(lhs) || self.is_string_expr(rhs)
            }
            ExprKind::Call { .. } => false,
            _ => false,
        }
    }

    fn invalidate_known(&mut self) {
        for v in self.known_strings.values_mut() {
            *v = None;
        }
    }
}

pub fn lower(program: &AstProgram) -> Result<Program, String> {
    let lowerer = Lowerer::new();
    lowerer.lower_program(program)
}
