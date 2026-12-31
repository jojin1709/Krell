//! Static restriction check: `extern "C"` calls are forbidden inside functions
//! annotated with `@allow` or `@limit` — directly, through helper functions,
//! through inline lambdas (`spawn`/`scope`/`race`/`map`/`filter`/`reduce`), or
//! through imported modules (which are already merged before `types::check`).

use std::collections::{HashMap, HashSet};

use parser::{Expr, ExprKind, Function, Program, Span, Stmt, StmtKind};

use crate::Diagnostic;

fn is_restricted(f: &Function) -> bool {
    f.annotations
        .iter()
        .any(|a| a.name == "allow" || a.name == "limit")
}

fn collect_refs_in_expr(
    expr: &Expr,
    extern_names: &HashSet<String>,
    func_names: &HashSet<String>,
    direct_extern: &mut Option<(String, Span)>,
    func_refs: &mut Vec<(String, Span)>,
) {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) => {}
        ExprKind::Var(name) => {
            if extern_names.contains(name) && direct_extern.is_none() {
                *direct_extern = Some((name.clone(), expr.span));
            } else if func_names.contains(name) {
                func_refs.push((name.clone(), expr.span));
            }
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, v, _) in fields {
                collect_refs_in_expr(v, extern_names, func_names, direct_extern, func_refs);
            }
        }
        ExprKind::ArrayLit { elements } => {
            for el in elements {
                collect_refs_in_expr(el, extern_names, func_names, direct_extern, func_refs);
            }
        }
        ExprKind::MapLit { entries } => {
            for (k, v) in entries {
                collect_refs_in_expr(k, extern_names, func_names, direct_extern, func_refs);
                collect_refs_in_expr(v, extern_names, func_names, direct_extern, func_refs);
            }
        }
        ExprKind::Field { object, .. } => {
            collect_refs_in_expr(object, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Index { object, index } => {
            collect_refs_in_expr(object, extern_names, func_names, direct_extern, func_refs);
            collect_refs_in_expr(index, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Unary { operand, .. } => {
            collect_refs_in_expr(operand, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_refs_in_expr(lhs, extern_names, func_names, direct_extern, func_refs);
            collect_refs_in_expr(rhs, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Call { callee, args } => {
            collect_refs_in_expr(callee, extern_names, func_names, direct_extern, func_refs);
            for a in args {
                collect_refs_in_expr(a, extern_names, func_names, direct_extern, func_refs);
            }
        }
        ExprKind::Try { expr: inner } => {
            collect_refs_in_expr(inner, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Or {
            expr: inner,
            fallback,
        } => {
            collect_refs_in_expr(inner, extern_names, func_names, direct_extern, func_refs);
            collect_refs_in_expr(fallback, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Catch {
            expr: inner, body, ..
        } => {
            collect_refs_in_expr(inner, extern_names, func_names, direct_extern, func_refs);
            collect_refs_in_stmts(body, extern_names, func_names, direct_extern, func_refs);
        }
        ExprKind::Lambda { body, .. } => {
            collect_refs_in_stmts(body, extern_names, func_names, direct_extern, func_refs);
        }
    }
}

fn collect_refs_in_stmts(
    stmts: &[Stmt],
    extern_names: &HashSet<String>,
    func_names: &HashSet<String>,
    direct_extern: &mut Option<(String, Span)>,
    func_refs: &mut Vec<(String, Span)>,
) {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { expr, .. }
            | StmtKind::VarDecl { expr, .. }
            | StmtKind::Assign { expr, .. }
            | StmtKind::ExprStmt { expr }
            | StmtKind::Fail { expr } => {
                collect_refs_in_expr(expr, extern_names, func_names, direct_extern, func_refs);
            }
            StmtKind::AssignPath { target, expr } => {
                collect_refs_in_expr(target, extern_names, func_names, direct_extern, func_refs);
                collect_refs_in_expr(expr, extern_names, func_names, direct_extern, func_refs);
            }
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                collect_refs_in_expr(cond, extern_names, func_names, direct_extern, func_refs);
                collect_refs_in_stmts(then, extern_names, func_names, direct_extern, func_refs);
                if let Some(eb) = else_branch {
                    collect_refs_in_stmts(eb, extern_names, func_names, direct_extern, func_refs);
                }
            }
            StmtKind::Match { expr, arms } => {
                collect_refs_in_expr(expr, extern_names, func_names, direct_extern, func_refs);
                for arm in arms {
                    collect_refs_in_stmts(
                        &arm.body,
                        extern_names,
                        func_names,
                        direct_extern,
                        func_refs,
                    );
                }
            }
            StmtKind::While { cond, body } => {
                collect_refs_in_expr(cond, extern_names, func_names, direct_extern, func_refs);
                collect_refs_in_stmts(body, extern_names, func_names, direct_extern, func_refs);
            }
            StmtKind::ForIn { iterable, body, .. } => {
                collect_refs_in_expr(iterable, extern_names, func_names, direct_extern, func_refs);
                collect_refs_in_stmts(body, extern_names, func_names, direct_extern, func_refs);
            }
            StmtKind::Return { expr: Some(expr) } => {
                collect_refs_in_expr(expr, extern_names, func_names, direct_extern, func_refs);
            }
            StmtKind::Return { expr: None } | StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

/// Reject any `extern "C"` call reachable from a function restricted by `@allow` or `@limit`.
pub fn check_no_extern_in_restricted(program: &Program) -> Result<(), Diagnostic> {
    if program.extern_funs.is_empty() {
        return Ok(());
    }
    let extern_names: HashSet<String> = program
        .extern_funs
        .iter()
        .map(|ef| ef.name.clone())
        .collect();
    let func_names: HashSet<String> = program.functions.iter().map(|f| f.name.clone()).collect();

    // Map each function to its direct extern call witness (if any) and referenced Krell functions.
    let mut reaches: HashMap<String, (String, Span, Option<String>)> = HashMap::new();
    let mut edges: HashMap<String, Vec<(String, Span)>> = HashMap::new();
    for f in &program.functions {
        let mut direct_extern = None;
        let mut refs = Vec::new();
        collect_refs_in_stmts(
            &f.body,
            &extern_names,
            &func_names,
            &mut direct_extern,
            &mut refs,
        );
        if let Some((ext, span)) = direct_extern {
            reaches.insert(f.name.clone(), (ext, span, None));
        }
        edges.insert(f.name.clone(), refs);
    }

    // Fixed-point propagation across helper functions, lambdas, scope/race/spawn, and imports.
    loop {
        let mut changed = false;
        for f in &program.functions {
            if reaches.contains_key(&f.name) {
                continue;
            }
            if let Some(refs) = edges.get(&f.name) {
                for (callee, span) in refs {
                    if let Some((ext, _, _)) = reaches.get(callee) {
                        reaches.insert(f.name.clone(), (ext.clone(), *span, Some(callee.clone())));
                        changed = true;
                        break;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    for f in &program.functions {
        if is_restricted(f) {
            if let Some((ext, span, via)) = reaches.get(&f.name) {
                let msg = match via {
                    Some(helper) => format!(
                        "cannot call extern \"C\" function '{ext}' inside restricted function '{}' (reached via '{helper}')",
                        f.name
                    ),
                    None => format!(
                        "cannot call extern \"C\" function '{ext}' inside restricted function '{}'",
                        f.name
                    ),
                };
                return Err(Diagnostic {
                    message: msg,
                    line: span.line,
                    col: span.col,
                    help: "extern \"C\" calls step outside Krell's @allow and @limit checks. Remove the extern \"C\" call or call it only from an unrestricted function.".to_string(),
                });
            }
        }
    }

    Ok(())
}
