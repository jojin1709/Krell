//! Minimal monomorphization for generic functions (`fun name[T, U](...) -> R`).
//!
//! Runs before type-checking and IR lowering so Cranelift emits native code for
//! each concrete instantiation with zero boxing or runtime overhead, while
//! preserving Krell's `err_out` ABI and RC refcounting rules verbatim.

use std::collections::{HashMap, HashSet, VecDeque};

use parser::{BinOp, Expr, ExprKind, Function, Program, Span, Stmt, StmtKind, TypeName, UnaryOp};

use crate::{diag, Diagnostic, Type};

const MAX_INSTANTIATIONS: usize = 512;

fn mangle_type_name(t: &TypeName) -> String {
    match t {
        TypeName::Int => "int".to_string(),
        TypeName::Float => "float".to_string(),
        TypeName::Bool => "bool".to_string(),
        TypeName::String => "string".to_string(),
        TypeName::Ptr => "ptr".to_string(),
        TypeName::Named(n) => n.clone(),
        TypeName::Generic(n, args) => {
            let parts: Vec<String> = args.iter().map(mangle_type_name).collect();
            format!("{n}__{}", parts.join("_"))
        }
        TypeName::Qualified(m, n) => format!("{m}_{n}"),
        TypeName::Array(inner) => format!("arr_{}", mangle_type_name(inner)),
        TypeName::Map(k, v) => format!("map_{}_{}", mangle_type_name(k), mangle_type_name(v)),
    }
}

fn type_name_display(t: &TypeName) -> String {
    match t {
        TypeName::Int => "int".to_string(),
        TypeName::Float => "float".to_string(),
        TypeName::Bool => "bool".to_string(),
        TypeName::String => "string".to_string(),
        TypeName::Ptr => "ptr".to_string(),
        TypeName::Named(n) => n.clone(),
        TypeName::Generic(n, args) => {
            let parts: Vec<String> = args.iter().map(type_name_display).collect();
            format!("{n}[{}]", parts.join(", "))
        }
        TypeName::Qualified(m, n) => format!("{m}.{n}"),
        TypeName::Array(inner) => format!("[{}]", type_name_display(inner)),
        TypeName::Map(k, v) => format!("map[{}, {}]", type_name_display(k), type_name_display(v)),
    }
}

fn subst_type_name(t: &TypeName, subst: &HashMap<String, TypeName>) -> TypeName {
    match t {
        TypeName::Named(n) => subst.get(n).cloned().unwrap_or_else(|| t.clone()),
        TypeName::Generic(n, args) => TypeName::Generic(
            n.clone(),
            args.iter().map(|a| subst_type_name(a, subst)).collect(),
        ),
        TypeName::Array(inner) => TypeName::Array(Box::new(subst_type_name(inner, subst))),
        TypeName::Map(k, v) => TypeName::Map(
            Box::new(subst_type_name(k, subst)),
            Box::new(subst_type_name(v, subst)),
        ),
        _ => t.clone(),
    }
}

fn unify_type_name(
    pattern: &TypeName,
    actual: &TypeName,
    type_params: &HashSet<String>,
    subst: &mut HashMap<String, TypeName>,
    span: Span,
    fn_name: &str,
) -> Result<(), Diagnostic> {
    match pattern {
        TypeName::Named(tp) if type_params.contains(tp) => {
            if let Some(prev) = subst.get(tp) {
                if prev != actual {
                    return Err(diag(
                        span,
                        format!(
                            "conflicting types for type parameter '{}' in call to '{}': '{}' vs '{}'",
                            tp,
                            fn_name,
                            type_name_display(prev),
                            type_name_display(actual)
                        ),
                        "Pass arguments with matching types for the same type parameter.",
                    ));
                }
            } else {
                subst.insert(tp.clone(), actual.clone());
            }
            Ok(())
        }
        TypeName::Array(p_inner) => {
            if let TypeName::Array(a_inner) = actual {
                unify_type_name(p_inner, a_inner, type_params, subst, span, fn_name)
            } else {
                Err(diag(
                    span,
                    format!(
                        "expected array type '{}' in call to '{}', found '{}'",
                        type_name_display(pattern),
                        fn_name,
                        type_name_display(actual)
                    ),
                    "Pass an array matching the parameter type.",
                ))
            }
        }
        TypeName::Map(pk, pv) => {
            if let TypeName::Map(ak, av) = actual {
                unify_type_name(pk, ak, type_params, subst, span, fn_name)?;
                unify_type_name(pv, av, type_params, subst, span, fn_name)
            } else {
                Err(diag(
                    span,
                    format!(
                        "expected map type '{}' in call to '{}', found '{}'",
                        type_name_display(pattern),
                        fn_name,
                        type_name_display(actual)
                    ),
                    "Pass a map matching the parameter type.",
                ))
            }
        }
        _ => Ok(()),
    }
}

fn subst_stmt_types(s: &mut Stmt, subst: &HashMap<String, TypeName>) {
    match &mut s.kind {
        StmtKind::Let { ty, .. } | StmtKind::VarDecl { ty, .. } => {
            if let Some(t) = ty {
                *t = subst_type_name(t, subst);
            }
        }
        StmtKind::If {
            then, else_branch, ..
        } => {
            for st in then {
                subst_stmt_types(st, subst);
            }
            if let Some(eb) = else_branch {
                for st in eb {
                    subst_stmt_types(st, subst);
                }
            }
        }
        StmtKind::While { body, .. } | StmtKind::ForIn { body, .. } => {
            for st in body {
                subst_stmt_types(st, subst);
            }
        }
        StmtKind::Match { arms, .. } => {
            for arm in arms {
                for st in &mut arm.body {
                    subst_stmt_types(st, subst);
                }
            }
        }
        StmtKind::ExprStmt { expr: e } | StmtKind::Return { expr: Some(e) } => {
            subst_expr_types(e, subst)
        }
        _ => {}
    }
}

fn subst_expr_types(e: &mut Expr, subst: &HashMap<String, TypeName>) {
    if let ExprKind::Lambda { params, ret, body } = &mut e.kind {
        for (_, pty, _) in params {
            *pty = subst_type_name(pty, subst);
        }
        if let Some(rt) = ret {
            *rt = subst_type_name(rt, subst);
        }
        for st in body {
            subst_stmt_types(st, subst);
        }
    }
}

#[derive(Clone)]
struct FnSig {
    ret: Option<TypeName>,
}

struct MonoCtx {
    templates: HashMap<String, Function>,
    fn_sigs: HashMap<String, FnSig>,
    struct_fields: HashMap<String, HashMap<String, TypeName>>,
    enum_names: HashSet<String>,
    instantiated: HashSet<String>,
    worklist: VecDeque<Function>,
    output: Vec<Function>,
    total_instantiations: usize,
}

impl MonoCtx {
    fn infer_expr_type(&self, e: &Expr, env: &HashMap<String, TypeName>) -> Option<TypeName> {
        match &e.kind {
            ExprKind::Int(_) => Some(TypeName::Int),
            ExprKind::Float(_) => Some(TypeName::Float),
            ExprKind::Bool(_) => Some(TypeName::Bool),
            ExprKind::Str(_) => Some(TypeName::String),
            ExprKind::Var(name) => env.get(name).cloned(),
            ExprKind::StructLit { name, .. } => Some(TypeName::Named(name.clone())),
            ExprKind::ArrayLit { elements } => {
                let first = elements.first()?;
                let ety = self.infer_expr_type(first, env)?;
                Some(TypeName::Array(Box::new(ety)))
            }
            ExprKind::MapLit { entries } => {
                let (k, v) = entries.first()?;
                let kty = self.infer_expr_type(k, env)?;
                let vty = self.infer_expr_type(v, env)?;
                Some(TypeName::Map(Box::new(kty), Box::new(vty)))
            }
            ExprKind::Field { object, name } => {
                if let ExprKind::Var(enum_name) = &object.kind {
                    if self.enum_names.contains(enum_name) {
                        return Some(TypeName::Named(enum_name.clone()));
                    }
                }
                let obj_ty = self.infer_expr_type(object, env)?;
                if let TypeName::Named(sname) = obj_ty {
                    return self.struct_fields.get(&sname)?.get(name).cloned();
                }
                None
            }
            ExprKind::Index { object, .. } => match self.infer_expr_type(object, env)? {
                TypeName::Array(inner) => Some(*inner),
                TypeName::Map(_, val) => Some(*val),
                _ => None,
            },
            ExprKind::Unary { op, operand } => match op {
                UnaryOp::Not => Some(TypeName::Bool),
                UnaryOp::Neg => self.infer_expr_type(operand, env),
            },
            ExprKind::Binary { op, lhs, .. } => match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or => Some(TypeName::Bool),
                _ => self.infer_expr_type(lhs, env),
            },
            ExprKind::Try { expr } => self.infer_expr_type(expr, env),
            ExprKind::Or { expr, .. } => self.infer_expr_type(expr, env),
            ExprKind::Catch { expr, .. } => self.infer_expr_type(expr, env),
            ExprKind::Call { callee, args } => {
                if let ExprKind::Var(name) = &callee.kind {
                    if name == "len" || name == "strlen" || name == "llabs" || name == "race" {
                        return Some(TypeName::Int);
                    }
                    if name == "str" || name == "json_stringify" || name == "prop_string" {
                        return Some(TypeName::String);
                    }
                    if name == "prop_int" {
                        return Some(TypeName::Int);
                    }
                    if name == "prop_float" {
                        return Some(TypeName::Float);
                    }
                    if name == "prop_bool" {
                        return Some(TypeName::Bool);
                    }
                    if name == "prop_int_array" {
                        return Some(TypeName::Array(Box::new(TypeName::Int)));
                    }
                    if let Some(sig) = self.fn_sigs.get(name) {
                        return sig.ret.clone();
                    }
                    if let Some(tpl) = self.templates.get(name) {
                        let tp_set: HashSet<String> = tpl.type_params.iter().cloned().collect();
                        let mut subst = HashMap::new();
                        for (i, a) in args.iter().enumerate() {
                            if let (Some(aty), Some((_, pty, _))) =
                                (self.infer_expr_type(a, env), tpl.params.get(i))
                            {
                                let _ = unify_type_name(
                                    pty, &aty, &tp_set, &mut subst, e.span, &tpl.name,
                                );
                            }
                        }
                        return tpl.ret.as_ref().map(|r| subst_type_name(r, &subst));
                    }
                } else if let ExprKind::Field { object, name } = &callee.kind {
                    if let Some(TypeName::Named(sname)) = self.infer_expr_type(object, env) {
                        let mname = format!("{sname}__{name}");
                        if let Some(sig) = self.fn_sigs.get(&mname) {
                            return sig.ret.clone();
                        }
                    }
                }
                None
            }
            ExprKind::Lambda { ret, .. } => ret.clone(),
        }
    }

    fn instantiate(
        &mut self,
        tpl: &Function,
        arg_types: &[TypeName],
        span: Span,
    ) -> Result<(String, Option<TypeName>), Diagnostic> {
        let tp_set: HashSet<String> = tpl.type_params.iter().cloned().collect();
        let mut subst: HashMap<String, TypeName> = HashMap::new();
        for (i, (_, pty, _)) in tpl.params.iter().enumerate() {
            unify_type_name(pty, &arg_types[i], &tp_set, &mut subst, span, &tpl.name)?;
        }
        for tp in &tpl.type_params {
            if !subst.contains_key(tp) {
                return Err(diag(
                    span,
                    format!(
                        "could not infer type parameter '{}' in call to '{}'",
                        tp, tpl.name
                    ),
                    "Ensure every type parameter appears in at least one function parameter.",
                ));
            }
        }
        let concrete_args: Vec<String> = tpl
            .type_params
            .iter()
            .map(|tp| mangle_type_name(&subst[tp]))
            .collect();
        let mangled = format!("{}__{}", tpl.name, concrete_args.join("__"));
        let ret_sub = tpl.ret.as_ref().map(|r| subst_type_name(r, &subst));

        if self.instantiated.insert(mangled.clone()) {
            self.total_instantiations += 1;
            if self.total_instantiations > MAX_INSTANTIATIONS {
                return Err(diag(
                    span,
                    format!("generic instantiation limit ({MAX_INSTANTIATIONS}) exceeded"),
                    "Check for infinitely recursive generic function instantiations.",
                ));
            }
            let mut inst = tpl.clone();
            inst.name = mangled.clone();
            inst.type_params = Vec::new();
            for (_, pty, _) in &mut inst.params {
                *pty = subst_type_name(pty, &subst);
            }
            inst.ret = ret_sub.clone();
            for st in &mut inst.body {
                subst_stmt_types(st, &subst);
            }
            self.fn_sigs.insert(
                mangled.clone(),
                FnSig {
                    ret: inst.ret.clone(),
                },
            );
            self.worklist.push_back(inst);
        }
        Ok((mangled, ret_sub))
    }

    fn rewrite_expr(
        &mut self,
        e: &mut Expr,
        env: &mut HashMap<String, TypeName>,
    ) -> Result<(), Diagnostic> {
        match &mut e.kind {
            ExprKind::Call { callee, args } => {
                for a in args.iter_mut() {
                    self.rewrite_expr(a, env)?;
                }
                let maybe_name = if let ExprKind::Var(name) = &callee.kind {
                    if self.templates.contains_key(name) {
                        Some(name.clone())
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(name) = maybe_name {
                    let tpl = self.templates[&name].clone();
                    if args.len() != tpl.params.len() {
                        return Err(diag(
                            e.span,
                            format!(
                                "function '{}' expects {} argument(s), found {}",
                                name,
                                tpl.params.len(),
                                args.len()
                            ),
                            "Check the number of arguments passed to this generic function.",
                        ));
                    }
                    let mut arg_types = Vec::with_capacity(args.len());
                    for a in args.iter() {
                        let Some(ty) = self.infer_expr_type(a, env) else {
                            return Err(diag(
                                a.span,
                                format!(
                                    "could not infer concrete type for argument in call to '{}'",
                                    name
                                ),
                                "Bind the argument to a typed variable or pass a concrete literal.",
                            ));
                        };
                        arg_types.push(ty);
                    }
                    let (mangled, _) = self.instantiate(&tpl, &arg_types, e.span)?;
                    callee.kind = ExprKind::Var(mangled);
                    return Ok(());
                }
                self.rewrite_expr(callee, env)?;
            }
            ExprKind::StructLit { fields, .. } => {
                for (_, fe, _) in fields {
                    self.rewrite_expr(fe, env)?;
                }
            }
            ExprKind::ArrayLit { elements } => {
                for el in elements {
                    self.rewrite_expr(el, env)?;
                }
            }
            ExprKind::MapLit { entries } => {
                for (k, v) in entries {
                    self.rewrite_expr(k, env)?;
                    self.rewrite_expr(v, env)?;
                }
            }
            ExprKind::Field { object, .. } => self.rewrite_expr(object, env)?,
            ExprKind::Index { object, index } => {
                self.rewrite_expr(object, env)?;
                self.rewrite_expr(index, env)?;
            }
            ExprKind::Unary { operand, .. } => self.rewrite_expr(operand, env)?,
            ExprKind::Binary { lhs, rhs, .. } => {
                self.rewrite_expr(lhs, env)?;
                self.rewrite_expr(rhs, env)?;
            }
            ExprKind::Try { expr } => self.rewrite_expr(expr, env)?,
            ExprKind::Or { expr, fallback } => {
                self.rewrite_expr(expr, env)?;
                self.rewrite_expr(fallback, env)?;
            }
            ExprKind::Catch {
                expr,
                err_name,
                body,
                ..
            } => {
                self.rewrite_expr(expr, env)?;
                let mut sub = env.clone();
                sub.insert(err_name.clone(), TypeName::String);
                for st in body {
                    self.rewrite_stmt(st, &mut sub)?;
                }
            }
            ExprKind::Lambda { params, body, .. } => {
                let mut sub = env.clone();
                for (pn, pt, _) in params {
                    sub.insert(pn.clone(), pt.clone());
                }
                for st in body {
                    self.rewrite_stmt(st, &mut sub)?;
                }
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => {}
            ExprKind::Var(_) => {}
        }
        Ok(())
    }

    fn rewrite_stmt(
        &mut self,
        s: &mut Stmt,
        env: &mut HashMap<String, TypeName>,
    ) -> Result<(), Diagnostic> {
        match &mut s.kind {
            StmtKind::Let { name, ty, expr } | StmtKind::VarDecl { name, ty, expr } => {
                self.rewrite_expr(expr, env)?;
                let inferred = ty.clone().or_else(|| self.infer_expr_type(expr, env));
                if let Some(t) = inferred {
                    env.insert(name.clone(), t);
                }
            }
            StmtKind::Assign { expr, .. } | StmtKind::AssignPath { expr, .. } => {
                self.rewrite_expr(expr, env)?;
            }
            StmtKind::ExprStmt { expr: e } => self.rewrite_expr(e, env)?,
            StmtKind::Return { expr: Some(e) } => self.rewrite_expr(e, env)?,
            StmtKind::Fail { expr } => self.rewrite_expr(expr, env)?,
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                self.rewrite_expr(cond, env)?;
                let mut tenv = env.clone();
                for st in then {
                    self.rewrite_stmt(st, &mut tenv)?;
                }
                if let Some(eb) = else_branch {
                    let mut eenv = env.clone();
                    for st in eb {
                        self.rewrite_stmt(st, &mut eenv)?;
                    }
                }
            }
            StmtKind::While { cond, body } => {
                self.rewrite_expr(cond, env)?;
                let mut benv = env.clone();
                for st in body {
                    self.rewrite_stmt(st, &mut benv)?;
                }
            }
            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                self.rewrite_expr(iterable, env)?;
                let mut benv = env.clone();
                if let Some(TypeName::Array(inner)) = self.infer_expr_type(iterable, env) {
                    benv.insert(var_name.clone(), *inner);
                }
                for st in body {
                    self.rewrite_stmt(st, &mut benv)?;
                }
            }
            StmtKind::Match { expr, arms } => {
                self.rewrite_expr(expr, env)?;
                for arm in arms {
                    let mut aenv = env.clone();
                    for st in &mut arm.body {
                        self.rewrite_stmt(st, &mut aenv)?;
                    }
                }
            }
            StmtKind::Return { expr: None } | StmtKind::Break | StmtKind::Continue => {}
        }
        Ok(())
    }
}

/// Monomorphize generic structs (`struct Box[T]`), generic enums (`enum Option[T]`),
/// and generic functions (`fun f[T](...) -> R`) in `program`.
/// Generic templates are removed and replaced with concrete Cranelift-ready
/// instantiations (`Box__int`, `Option__string`, `f__int`, ...).
pub fn monomorphize(program: &Program) -> Result<Program, Diagnostic> {
    let has_gen_types = program.structs.iter().any(|s| !s.type_params.is_empty())
        || program.enums.iter().any(|e| !e.type_params.is_empty());
    let has_gen_fns = program.functions.iter().any(|f| !f.type_params.is_empty());
    if !has_gen_types && !has_gen_fns {
        return Ok(program.clone());
    }

    let mut out = if has_gen_fns {
        monomorphize_functions(program)?
    } else {
        program.clone()
    };

    if has_gen_types {
        monomorphize_types(&mut out)?;
    }

    Ok(out)
}

fn monomorphize_functions(program: &Program) -> Result<Program, Diagnostic> {
    let mut templates = HashMap::new();
    let mut fn_sigs = HashMap::new();
    let mut worklist = VecDeque::new();
    for f in &program.functions {
        if f.type_params.is_empty() {
            fn_sigs.insert(f.name.clone(), FnSig { ret: f.ret.clone() });
            worklist.push_back(f.clone());
        } else {
            templates.insert(f.name.clone(), f.clone());
        }
    }
    for ef in &program.extern_funs {
        fn_sigs.insert(
            ef.name.clone(),
            FnSig {
                ret: ef.ret.clone(),
            },
        );
    }
    let mut struct_fields = HashMap::new();
    for sd in &program.structs {
        let mut fields = HashMap::new();
        for sf in &sd.fields {
            fields.insert(sf.name.clone(), sf.ty.clone());
        }
        struct_fields.insert(sd.name.clone(), fields);
    }
    let enum_names: HashSet<String> = program.enums.iter().map(|e| e.name.clone()).collect();

    let mut ctx = MonoCtx {
        templates,
        fn_sigs,
        struct_fields,
        enum_names,
        instantiated: HashSet::new(),
        worklist,
        output: Vec::new(),
        total_instantiations: 0,
    };

    while let Some(mut f) = ctx.worklist.pop_front() {
        let mut env = HashMap::new();
        for (pn, pt, _) in &f.params {
            env.insert(pn.clone(), pt.clone());
        }
        for st in &mut f.body {
            ctx.rewrite_stmt(st, &mut env)?;
        }
        ctx.output.push(f);
    }

    let _ = Type::Int;
    Ok(Program {
        imports: program.imports.clone(),
        structs: program.structs.clone(),
        enums: program.enums.clone(),
        interfaces: program.interfaces.clone(),
        impl_checks: program.impl_checks.clone(),
        extern_funs: program.extern_funs.clone(),
        functions: ctx.output,
    })
}

struct TypeMonoCtx {
    struct_templates: HashMap<String, parser::StructDef>,
    enum_templates: HashMap<String, parser::EnumDef>,
    inst_structs: HashMap<String, parser::StructDef>,
    inst_enums: HashMap<String, parser::EnumDef>,
    total: usize,
}

impl TypeMonoCtx {
    fn instantiate_type_name(&mut self, ty: &mut TypeName, span: Span) -> Result<(), Diagnostic> {
        match ty {
            TypeName::Array(inner) => self.instantiate_type_name(inner, span),
            TypeName::Map(k, v) => {
                self.instantiate_type_name(k, span)?;
                self.instantiate_type_name(v, span)
            }
            TypeName::Generic(base, args) => {
                let mut resolved_args = args.clone();
                for a in &mut resolved_args {
                    self.instantiate_type_name(a, span)?;
                }
                let mangled = self.ensure_instantiated(base, &resolved_args, span)?;
                *ty = TypeName::Named(mangled);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn ensure_instantiated(
        &mut self,
        base: &str,
        args: &[TypeName],
        span: Span,
    ) -> Result<String, Diagnostic> {
        let parts: Vec<String> = args.iter().map(mangle_type_name).collect();
        let mangled = format!("{base}__{}", parts.join("_"));

        if let Some(tpl) = self.struct_templates.get(base).cloned() {
            if tpl.type_params.len() != args.len() {
                return Err(diag(
                    span,
                    format!(
                        "generic struct '{base}' expects {} type argument(s), found {}",
                        tpl.type_params.len(),
                        args.len()
                    ),
                    format!(
                        "Provide {} type argument(s), e.g. `{base}[int]`.",
                        tpl.type_params.len()
                    ),
                ));
            }
            if !self.inst_structs.contains_key(&mangled) {
                self.total += 1;
                if self.total > MAX_INSTANTIATIONS {
                    return Err(diag(
                        span,
                        "too many generic type instantiations (limit 512)",
                        "Check for infinite recursive generic type instantiation.",
                    ));
                }
                let subst: HashMap<String, TypeName> = tpl
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                let mut fields = tpl.fields.clone();
                // Insert placeholder first to allow recursive `[Node[T]]` references.
                self.inst_structs.insert(
                    mangled.clone(),
                    parser::StructDef {
                        name: mangled.clone(),
                        name_span: tpl.name_span,
                        is_pub: tpl.is_pub,
                        type_params: Vec::new(),
                        annotations: tpl.annotations.clone(),
                        fields: Vec::new(),
                    },
                );
                for f in &mut fields {
                    f.ty = subst_type_name(&f.ty, &subst);
                    self.instantiate_type_name(&mut f.ty, f.span)?;
                }
                if let Some(slot) = self.inst_structs.get_mut(&mangled) {
                    slot.fields = fields;
                }
            }
            return Ok(mangled);
        }

        if let Some(tpl) = self.enum_templates.get(base).cloned() {
            if tpl.type_params.len() != args.len() {
                return Err(diag(
                    span,
                    format!(
                        "generic enum '{base}' expects {} type argument(s), found {}",
                        tpl.type_params.len(),
                        args.len()
                    ),
                    format!(
                        "Provide {} type argument(s), e.g. `{base}[int]`.",
                        tpl.type_params.len()
                    ),
                ));
            }
            if !self.inst_enums.contains_key(&mangled) {
                self.total += 1;
                if self.total > MAX_INSTANTIATIONS {
                    return Err(diag(
                        span,
                        "too many generic type instantiations (limit 512)",
                        "Check for infinite recursive generic type instantiation.",
                    ));
                }
                let subst: HashMap<String, TypeName> = tpl
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                // Insert placeholder first so nested/recursive references won't loop.
                self.inst_enums.insert(
                    mangled.clone(),
                    parser::EnumDef {
                        name: mangled.clone(),
                        name_span: tpl.name_span,
                        is_pub: tpl.is_pub,
                        type_params: Vec::new(),
                        variants: Vec::new(),
                    },
                );
                let mut variants = tpl.variants.clone();
                for v in &mut variants {
                    if let Some(ref mut pty) = v.payload {
                        *pty = subst_type_name(pty, &subst);
                        self.instantiate_type_name(pty, v.span)?;
                    }
                }
                if let Some(slot) = self.inst_enums.get_mut(&mangled) {
                    slot.variants = variants;
                }
            }
            return Ok(mangled);
        }

        Err(diag(
            span,
            format!("type '{base}' does not take generic type arguments"),
            "Declare it with type parameters, e.g. `struct Box[T] { value: T }`.",
        ))
    }

    fn ensure_mangled_name_if_generic(&mut self, name: &str, span: Span) -> Result<(), Diagnostic> {
        if self.inst_structs.contains_key(name) || self.inst_enums.contains_key(name) {
            return Ok(());
        }
        let Some((base, rest)) = name.split_once("__") else {
            return Ok(());
        };
        if !self.struct_templates.contains_key(base) && !self.enum_templates.contains_key(base) {
            return Ok(());
        }
        let parts: Vec<TypeName> = rest.split('_').map(unmangle_simple_type).collect();
        let _ = self.ensure_instantiated(base, &parts, span)?;
        Ok(())
    }

    fn walk_expr(&mut self, expr: &mut Expr) -> Result<(), Diagnostic> {
        match &mut expr.kind {
            ExprKind::StructLit { name, fields } => {
                self.ensure_mangled_name_if_generic(name, expr.span)?;
                for (_, fe, _) in fields {
                    self.walk_expr(fe)?;
                }
            }
            ExprKind::ArrayLit { elements } => {
                for el in elements {
                    self.walk_expr(el)?;
                }
            }
            ExprKind::MapLit { entries } => {
                for (k, v) in entries {
                    self.walk_expr(k)?;
                    self.walk_expr(v)?;
                }
            }
            ExprKind::Field { object, .. } => {
                if let ExprKind::Var(name) = &object.kind {
                    self.ensure_mangled_name_if_generic(name, object.span)?;
                }
                self.walk_expr(object)?;
            }
            ExprKind::Index { object, index } => {
                self.walk_expr(object)?;
                self.walk_expr(index)?;
            }
            ExprKind::Unary { operand, .. } => self.walk_expr(operand)?,
            ExprKind::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs)?;
                self.walk_expr(rhs)?;
            }
            ExprKind::Call { callee, args } => {
                self.walk_expr(callee)?;
                for a in args {
                    self.walk_expr(a)?;
                }
            }
            ExprKind::Try { expr: inner } => self.walk_expr(inner)?,
            ExprKind::Or {
                expr: inner,
                fallback,
            } => {
                self.walk_expr(inner)?;
                self.walk_expr(fallback)?;
            }
            ExprKind::Catch {
                expr: inner, body, ..
            } => {
                self.walk_expr(inner)?;
                for st in body {
                    self.walk_stmt(st)?;
                }
            }
            ExprKind::Lambda {
                params, ret, body, ..
            } => {
                for (_, pt, psp) in params {
                    self.instantiate_type_name(pt, *psp)?;
                }
                if let Some(rt) = ret {
                    self.instantiate_type_name(rt, expr.span)?;
                }
                for st in body {
                    self.walk_stmt(st)?;
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::Var(_) => {}
        }
        Ok(())
    }

    fn walk_stmt(&mut self, stmt: &mut Stmt) -> Result<(), Diagnostic> {
        let sp = stmt.span;
        match &mut stmt.kind {
            StmtKind::Let { ty, expr, .. } | StmtKind::VarDecl { ty, expr, .. } => {
                if let Some(t) = ty {
                    self.instantiate_type_name(t, sp)?;
                }
                self.walk_expr(expr)?;
            }
            StmtKind::Assign { expr, .. }
            | StmtKind::ExprStmt { expr }
            | StmtKind::Fail { expr } => {
                self.walk_expr(expr)?;
            }
            StmtKind::AssignPath { target, expr } => {
                self.walk_expr(target)?;
                self.walk_expr(expr)?;
            }
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                self.walk_expr(cond)?;
                for s in then {
                    self.walk_stmt(s)?;
                }
                if let Some(eb) = else_branch {
                    for s in eb {
                        self.walk_stmt(s)?;
                    }
                }
            }
            StmtKind::Match { expr, arms } => {
                self.walk_expr(expr)?;
                for arm in arms {
                    if let parser::MatchPattern::EnumVariant { enum_name, .. } = &arm.pattern {
                        self.ensure_mangled_name_if_generic(enum_name, arm.span)?;
                    }
                    for s in &mut arm.body {
                        self.walk_stmt(s)?;
                    }
                }
            }
            StmtKind::While { cond, body } => {
                self.walk_expr(cond)?;
                for s in body {
                    self.walk_stmt(s)?;
                }
            }
            StmtKind::ForIn { iterable, body, .. } => {
                self.walk_expr(iterable)?;
                for s in body {
                    self.walk_stmt(s)?;
                }
            }
            StmtKind::Return { expr: Some(expr) } => self.walk_expr(expr)?,
            StmtKind::Return { expr: None } | StmtKind::Break | StmtKind::Continue => {}
        }
        Ok(())
    }
}

fn unmangle_simple_type(s: &str) -> TypeName {
    match s {
        "int" => TypeName::Int,
        "float" => TypeName::Float,
        "bool" => TypeName::Bool,
        "string" => TypeName::String,
        "ptr" => TypeName::Ptr,
        other => TypeName::Named(other.to_string()),
    }
}

fn monomorphize_types(program: &mut Program) -> Result<(), Diagnostic> {
    let mut struct_templates = HashMap::new();
    let mut concrete_structs = Vec::new();
    for s in program.structs.drain(..) {
        if s.type_params.is_empty() {
            concrete_structs.push(s);
        } else {
            struct_templates.insert(s.name.clone(), s);
        }
    }
    let mut enum_templates = HashMap::new();
    let mut concrete_enums = Vec::new();
    for e in program.enums.drain(..) {
        if e.type_params.is_empty() {
            concrete_enums.push(e);
        } else {
            enum_templates.insert(e.name.clone(), e);
        }
    }

    let mut ctx = TypeMonoCtx {
        struct_templates,
        enum_templates,
        inst_structs: HashMap::new(),
        inst_enums: HashMap::new(),
        total: 0,
    };

    for s in &mut concrete_structs {
        for f in &mut s.fields {
            ctx.instantiate_type_name(&mut f.ty, f.span)?;
        }
    }
    for f in &mut program.functions {
        for (_, pt, psp) in &mut f.params {
            ctx.instantiate_type_name(pt, *psp)?;
        }
        if let Some(rt) = &mut f.ret {
            ctx.instantiate_type_name(rt, f.name_span)?;
        }
        for st in &mut f.body {
            ctx.walk_stmt(st)?;
        }
    }

    concrete_structs.extend(ctx.inst_structs.into_values());
    concrete_enums.extend(ctx.inst_enums.into_values());
    program.structs = concrete_structs;
    program.enums = concrete_enums;
    Ok(())
}
