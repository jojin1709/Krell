//! Krell type checker.
//!
//! Walks the AST produced by the parser and checks:
//! - struct definitions (duplicates, unknown field types, direct self-containment cycles)
//! - variable declarations (`let` immutable name, `var` mutable name) and optional `: type`
//! - lvalue field/index assignments (allowed through both `let` and `var`, and parameters)
//! - type inference for `let`/`var`, struct literals, array literals, and contextual empty `[]`
//! - builtins `say`, `len`, `push`
//! - `for x in xs { ... }` loops
//! - arithmetic/comparison operator type rules
//! - function arity and argument/return type matching
//! - `if`/`else` branch type agreement and boolean conditions
//!
//! The checker never panics; all problems are reported as `Diagnostic` with span and hint.

use parser::{
    AnnValue, Annotation, BinOp, EnumDef, Expr, ExprKind, Function, MatchArm, MatchPattern,
    Program, Span, Stmt, StmtKind, StructDef, TypeName, UnaryOp,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Int,
    Float,
    Bool,
    String,
    Ptr,
    Struct(String),
    Enum(String),
    Array(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Json,
    Fallible(Box<Type>),
    None,
}

impl Type {
    pub fn display_name(&self) -> String {
        match self {
            Type::Int => "int".to_string(),
            Type::Float => "float".to_string(),
            Type::Bool => "bool".to_string(),
            Type::String => "string".to_string(),
            Type::Ptr => "ptr".to_string(),
            Type::Struct(name) => name.clone(),
            Type::Enum(name) => name.clone(),
            Type::Array(inner) => format!("[{}]", inner.display_name()),
            Type::Map(k, v) => format!("map[{}, {}]", k.display_name(), v.display_name()),
            Type::Json => "json".to_string(),
            Type::Fallible(inner) => {
                if **inner == Type::None {
                    "!".to_string()
                } else {
                    format!("{} !", inner.display_name())
                }
            }
            Type::None => "no value".to_string(),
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
    is_fallible: bool,
}

struct StructInfo {
    fields: HashMap<String, (Type, Span)>,
    order: Vec<String>,
}

struct Checker {
    scopes: Vec<HashMap<String, Binding>>,
    func_defs: Vec<Function>,
    extern_defs: Vec<parser::ExternFun>,
    funcs: HashMap<String, Function>,
    synthetic_funcs: HashSet<String>,
    struct_defs: Vec<StructDef>,
    structs: HashMap<String, StructInfo>,
    enum_defs: Vec<EnumDef>,
    enums: HashMap<String, Vec<(String, Option<Type>)>>,
    interface_defs: Vec<parser::InterfaceDef>,
    impl_checks: Vec<parser::InterfaceImpl>,
    loop_depth: usize,
    cur_fn_fallible: bool,
    cur_fn_declared: Option<Type>,
}

impl Checker {
    fn new(program: &Program) -> Checker {
        Checker {
            scopes: vec![HashMap::new()],
            func_defs: program.functions.clone(),
            extern_defs: program.extern_funs.clone(),
            funcs: HashMap::new(),
            synthetic_funcs: HashSet::new(),
            struct_defs: program.structs.clone(),
            structs: HashMap::new(),
            enum_defs: program.enums.clone(),
            enums: HashMap::new(),
            interface_defs: program.interfaces.clone(),
            impl_checks: program.impl_checks.clone(),
            loop_depth: 0,
            cur_fn_fallible: false,
            cur_fn_declared: None,
        }
    }

    fn register_functions(&mut self) -> Result<(), Diagnostic> {
        for f in &self.func_defs {
            if self.funcs.contains_key(&f.name) {
                return Err(diag(
                    f.name_span,
                    format!("function '{}' is already defined", f.name),
                    "Give each function a unique name.",
                ));
            }
            self.funcs.insert(f.name.clone(), f.clone());
        }
        Ok(())
    }

    fn is_valid_map_key(t: &Type) -> bool {
        matches!(t, Type::Int | Type::Bool | Type::String)
    }

    fn resolve_type(&self, t: &TypeName, span: Span) -> Result<Type, Diagnostic> {
        match t {
            TypeName::Int => Ok(Type::Int),
            TypeName::Float => Ok(Type::Float),
            TypeName::Bool => Ok(Type::Bool),
            TypeName::String => Ok(Type::String),
            TypeName::Ptr => Ok(Type::Ptr),
            TypeName::Named(name) => {
                if name == "json" {
                    Ok(Type::Json)
                } else if self.structs.contains_key(name) {
                    Ok(Type::Struct(name.clone()))
                } else if self.enums.contains_key(name) {
                    Ok(Type::Enum(name.clone()))
                } else {
                    Err(diag(
                        span,
                        format!("unknown type '{}'", name),
                        "Define this struct or enum before using it as a type.",
                    ))
                }
            }
            TypeName::Qualified(module, name) => Err(diag(
                span,
                format!("unresolved module type '{}.{}'", module, name),
                "Make sure the module is imported with `import \"...\"`.",
            )),
            TypeName::Array(inner) => {
                let inner_ty = self.resolve_type(inner, span)?;
                Ok(Type::Array(Box::new(inner_ty)))
            }
            TypeName::Map(k, v) => {
                let kt = self.resolve_type(k, span)?;
                if !Self::is_valid_map_key(&kt) {
                    return Err(diag(
                        span,
                        format!("type {} cannot be used as a map key", kt.display_name()),
                        "Map keys must be int, bool, or string.",
                    ));
                }
                let vt = self.resolve_type(v, span)?;
                Ok(Type::Map(Box::new(kt), Box::new(vt)))
            }
            TypeName::Generic(name, args) => {
                let parts: Vec<String> = args.iter().map(parser::mangle_type_name_arg).collect();
                let mangled = format!("{name}__{}", parts.join("_"));
                self.resolve_type(&TypeName::Named(mangled), span)
            }
        }
    }

    fn register_structs(&mut self) -> Result<(), Diagnostic> {
        // Pass 1: register struct names so forward references and `[Node]` work.
        for sd in &self.struct_defs {
            if self.structs.contains_key(&sd.name) {
                return Err(diag(
                    sd.name_span,
                    format!("struct '{}' is already defined", sd.name),
                    "Use a unique name for each struct definition.",
                ));
            }
            self.structs.insert(
                sd.name.clone(),
                StructInfo {
                    fields: HashMap::new(),
                    order: Vec::new(),
                },
            );
        }

        // Pass 2: resolve field types and reject duplicate field names.
        for sd in &self.struct_defs {
            let mut fields = HashMap::new();
            let mut order = Vec::new();
            for field in &sd.fields {
                if fields.contains_key(&field.name) {
                    return Err(diag(
                        field.span,
                        format!("duplicate field '{}' in struct '{}'", field.name, sd.name),
                        "Each field in a struct must have a unique name.",
                    ));
                }
                let ty = self.resolve_type(&field.ty, field.span)?;
                fields.insert(field.name.clone(), (ty, field.span));
                order.push(field.name.clone());
            }
            if let Some(info) = self.structs.get_mut(&sd.name) {
                info.fields = fields;
                info.order = order;
            }
        }

        // Pass 3: reject direct self-containment cycles (direct struct fields only;
        // indirect recursion through `[T]` is allowed).
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        let names: Vec<String> = self.struct_defs.iter().map(|s| s.name.clone()).collect();
        for name in &names {
            self.check_struct_cycle(name, &mut visiting, &mut visited)?;
        }

        // Pass 4: validate `@derive(json)` structs and register derived helpers.
        let mut derived_json: HashSet<String> = HashSet::new();
        for sd in &self.struct_defs {
            for ann in &sd.annotations {
                if ann.name != "derive" {
                    return Err(diag(
                        ann.span,
                        format!("annotation '@{}' is not supported on structs", ann.name),
                        "Only `@derive(json)` is supported on structs.",
                    ));
                }
                for (k, kspan, _, _) in &ann.args {
                    if k != "json" {
                        return Err(diag(
                            *kspan,
                            format!("unknown derive target '{k}'"),
                            "Use `@derive(json)` on a struct.",
                        ));
                    }
                    derived_json.insert(sd.name.clone());
                }
            }
        }
        for sd in &self.struct_defs {
            if !derived_json.contains(&sd.name) {
                continue;
            }
            if let Some(info) = self.structs.get(&sd.name) {
                for fname in &info.order {
                    if let Some((fty, fspan)) = info.fields.get(fname) {
                        match fty {
                            Type::Int | Type::Float | Type::Bool | Type::String | Type::Json => {}
                            Type::Struct(nested) if derived_json.contains(nested) => {}
                            Type::Struct(nested) => {
                                return Err(diag(
                                    *fspan,
                                    format!(
                                        "cannot derive json for struct '{}': nested struct '{}' does not have '@derive(json)'",
                                        sd.name, nested
                                    ),
                                    format!("Add `@derive(json)` above `struct {nested}`."),
                                ));
                            }
                            other => {
                                return Err(diag(
                                    *fspan,
                                    format!(
                                        "cannot derive json for field '{}.{}' of type {}",
                                        sd.name,
                                        fname,
                                        other.display_name()
                                    ),
                                    "Supported `@derive(json)` field types: int, float, bool, string, json, and nested `@derive(json)` structs.",
                                ));
                            }
                        }
                    }
                }
            }
            let sp = sd.name_span;
            let to_name = format!("{}__to_json", sd.name);
            self.synthetic_funcs.insert(to_name.clone());
            self.funcs.entry(to_name.clone()).or_insert(Function {
                name: to_name,
                name_span: sp,
                params: vec![("self".to_string(), TypeName::Named(sd.name.clone()), sp)],
                ret: Some(TypeName::Named("json".to_string())),
                is_fallible: true,
                is_pub: sd.is_pub,
                type_params: Vec::new(),
                annotations: Vec::new(),
                body: Vec::new(),
            });
            let from_name = format!("{}_from_json", sd.name);
            self.synthetic_funcs.insert(from_name.clone());
            self.funcs.entry(from_name.clone()).or_insert(Function {
                name: from_name,
                name_span: sp,
                params: vec![("j".to_string(), TypeName::Named("json".to_string()), sp)],
                ret: Some(TypeName::Named(sd.name.clone())),
                is_fallible: true,
                is_pub: sd.is_pub,
                type_params: Vec::new(),
                annotations: Vec::new(),
                body: Vec::new(),
            });
        }
        Ok(())
    }

    fn check_struct_cycle(
        &self,
        name: &str,
        visiting: &mut HashSet<String>,
        visited: &mut HashSet<String>,
    ) -> Result<(), Diagnostic> {
        if visited.contains(name) {
            return Ok(());
        }
        visiting.insert(name.to_string());
        if let Some(info) = self.structs.get(name) {
            for fname in &info.order {
                if let Some((Type::Struct(target), span)) = info.fields.get(fname) {
                    if visiting.contains(target) {
                        return Err(diag(
                            *span,
                            format!(
                                "struct '{}' cannot directly contain itself (via field '{}')",
                                name, fname
                            ),
                            "Wrap the recursive field in an array (e.g. `[Node]`) instead.",
                        ));
                    }
                    self.check_struct_cycle(target, visiting, visited)?;
                }
            }
        }
        visiting.remove(name);
        visited.insert(name.to_string());
        Ok(())
    }

    fn register_enums(&mut self) -> Result<(), Diagnostic> {
        for ed in &self.enum_defs {
            if self.enums.contains_key(&ed.name) || self.structs.contains_key(&ed.name) {
                return Err(diag(
                    ed.name_span,
                    format!("type '{}' is already defined", ed.name),
                    "Give each enum and struct a unique name.",
                ));
            }
            if ed.variants.is_empty() {
                return Err(diag(
                    ed.name_span,
                    format!("enum '{}' must declare at least one variant", ed.name),
                    "Add a variant inside the braces, e.g. `Red`.",
                ));
            }
            let mut seen = HashSet::new();
            let mut list = Vec::new();
            for v in &ed.variants {
                if !seen.insert(v.name.clone()) {
                    return Err(diag(
                        v.span,
                        format!("duplicate variant '{}' in enum '{}'", v.name, ed.name),
                        "Give each variant a unique name.",
                    ));
                }
                let payload_ty = match &v.payload {
                    Some(pt) => Some(self.resolve_type(pt, v.span)?),
                    None => None,
                };
                list.push((v.name.clone(), payload_ty));
            }
            self.enums.insert(ed.name.clone(), list);
        }
        Ok(())
    }

    fn register_extern_functions(&mut self) -> Result<(), Diagnostic> {
        for ef in self.extern_defs.clone() {
            if self.funcs.contains_key(&ef.name) {
                return Err(diag(
                    ef.name_span,
                    format!("function '{}' is already defined", ef.name),
                    "Give the extern declaration a unique name.",
                ));
            }
            for (pname, pty, pspan) in &ef.params {
                if !matches!(
                    pty,
                    TypeName::Int
                        | TypeName::Float
                        | TypeName::Bool
                        | TypeName::String
                        | TypeName::Ptr
                ) {
                    return Err(diag(
                        *pspan,
                        format!(
                            "unsupported C ABI parameter type for '{}' in extern function '{}'",
                            pname, ef.name
                        ),
                        "Supported extern \"C\" types are `int`, `float`, `bool`, and `string`.",
                    ));
                }
            }
            if let Some(rty) = &ef.ret {
                if !matches!(
                    rty,
                    TypeName::Int
                        | TypeName::Float
                        | TypeName::Bool
                        | TypeName::String
                        | TypeName::Ptr
                ) {
                    return Err(diag(
                        ef.name_span,
                        format!(
                            "unsupported C ABI return type in extern function '{}'",
                            ef.name
                        ),
                        "Supported extern \"C\" return types are `int`, `float`, `bool`, `string`, or void.",
                    ));
                }
            }
            self.synthetic_funcs.insert(ef.name.clone());
            self.funcs.insert(
                ef.name.clone(),
                Function {
                    name: ef.name,
                    name_span: ef.name_span,
                    params: ef.params,
                    ret: ef.ret,
                    is_fallible: false,
                    is_pub: false,
                    type_params: Vec::new(),
                    annotations: Vec::new(),
                    body: Vec::new(),
                },
            );
        }
        Ok(())
    }

    fn check_interfaces(&self) -> Result<(), Diagnostic> {
        let mut iface_map: HashMap<&str, &parser::InterfaceDef> = HashMap::new();
        for idef in &self.interface_defs {
            if iface_map.insert(idef.name.as_str(), idef).is_some() {
                return Err(diag(
                    idef.name_span,
                    format!("duplicate interface '{}'", idef.name),
                    "Give each interface a unique name.",
                ));
            }
        }
        for ic in &self.impl_checks {
            let Some(idef) = iface_map.get(ic.iface.as_str()).copied() else {
                return Err(diag(
                    ic.span,
                    format!("unknown interface '{}'", ic.iface),
                    format!("Declare `interface {} {{ ... }}` first.", ic.iface),
                ));
            };
            for m in &idef.methods {
                let full_name = format!("{}__{}", ic.target, m.name);
                let Some(f) = self.funcs.get(&full_name) else {
                    return Err(diag(
                        ic.span,
                        format!(
                            "type '{}' is missing method '{}' required by interface '{}'",
                            ic.target, m.name, ic.iface
                        ),
                        format!(
                            "Add `fun {}(...)` inside `impl {} for {}`.",
                            m.name, ic.iface, ic.target
                        ),
                    ));
                };
                if f.params.len() != m.params.len() {
                    return Err(diag(
                        f.name_span,
                        format!(
                            "method '{}.{}' has {} parameter(s), but interface '{}' requires {}",
                            ic.target,
                            m.name,
                            f.params.len(),
                            ic.iface,
                            m.params.len()
                        ),
                        "Match the parameter list declared in the interface.",
                    ));
                }
                for (i, (_, expected_tn, _)) in m.params.iter().enumerate() {
                    let expected_ty = match expected_tn {
                        TypeName::Named(n) if n == "Self" => Type::Struct(ic.target.clone()),
                        other => self.resolve_type(other, m.name_span)?,
                    };
                    let actual_ty = self.resolve_type(&f.params[i].1, f.params[i].2)?;
                    if actual_ty != expected_ty
                        && !(expected_tn == &TypeName::Named("Self".to_string())
                            && actual_ty == Type::Enum(ic.target.clone()))
                    {
                        return Err(diag(
                            f.params[i].2,
                            format!(
                                "method '{}.{}' parameter '{}' has type '{}', expected '{}'",
                                ic.target,
                                m.name,
                                f.params[i].0,
                                actual_ty.display_name(),
                                expected_ty.display_name()
                            ),
                            "Match the parameter type declared in the interface.",
                        ));
                    }
                }
                if f.is_fallible != m.is_fallible {
                    return Err(diag(
                        f.name_span,
                        format!(
                            "method '{}.{}' fallibility does not match interface '{}'",
                            ic.target, m.name, ic.iface
                        ),
                        "Include or omit `!` to match the interface signature.",
                    ));
                }
                let expected_ret = match &m.ret {
                    Some(rt) => Some(self.resolve_type(rt, m.name_span)?),
                    None => None,
                };
                let actual_ret = match &f.ret {
                    Some(rt) => Some(self.resolve_type(rt, f.name_span)?),
                    None => None,
                };
                if actual_ret != expected_ret {
                    return Err(diag(
                        f.name_span,
                        format!(
                            "method '{}.{}' return type does not match interface '{}'",
                            ic.target, m.name, ic.iface
                        ),
                        "Match the return type declared in the interface.",
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_program(&mut self) -> Result<(), Diagnostic> {
        self.register_structs()?;
        self.register_enums()?;
        self.register_functions()?;
        self.register_extern_functions()?;
        self.check_interfaces()?;
        let names: Vec<String> = self.funcs.keys().cloned().collect();
        for name in names {
            if let Some(f) = self.funcs.get(&name).cloned() {
                self.check_function(&f)?;
            }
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

    fn match_is_exhaustive(&self, arms: &[MatchArm]) -> bool {
        if arms
            .iter()
            .any(|a| matches!(a.pattern, MatchPattern::Wildcard))
        {
            return true;
        }
        let mut enum_name: Option<&str> = None;
        let mut enum_variants = HashSet::new();
        let mut saw_true = false;
        let mut saw_false = false;
        let mut saw_other = false;
        for arm in arms {
            match &arm.pattern {
                MatchPattern::EnumVariant {
                    enum_name: en,
                    variant,
                    ..
                } => match enum_name {
                    None => {
                        enum_name = Some(en.as_str());
                        enum_variants.insert(variant.as_str());
                    }
                    Some(prev) if prev == en.as_str() => {
                        enum_variants.insert(variant.as_str());
                    }
                    Some(_) => {
                        saw_other = true;
                    }
                },
                MatchPattern::Bool(true) => saw_true = true,
                MatchPattern::Bool(false) => saw_false = true,
                _ => saw_other = true,
            }
        }
        if saw_other {
            return false;
        }
        if let Some(en) = enum_name {
            return self
                .enums
                .get(en)
                .is_some_and(|all| all.iter().all(|(v, _)| enum_variants.contains(v.as_str())));
        }
        saw_true && saw_false
    }

    fn block_always_returns(&self, stmts: &[Stmt]) -> bool {
        for s in stmts {
            match &s.kind {
                StmtKind::Return { .. } | StmtKind::Fail { .. } => return true,
                StmtKind::If {
                    then,
                    else_branch: Some(else_stmts),
                    ..
                } if self.block_always_returns(then) && self.block_always_returns(else_stmts) => {
                    return true;
                }
                StmtKind::Match { arms, .. }
                    if self.match_is_exhaustive(arms)
                        && arms.iter().all(|a| self.block_always_returns(&a.body)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn block_always_exits(&self, stmts: &[Stmt]) -> bool {
        for s in stmts {
            match &s.kind {
                StmtKind::Return { .. }
                | StmtKind::Fail { .. }
                | StmtKind::Break
                | StmtKind::Continue => return true,
                StmtKind::If {
                    then,
                    else_branch: Some(else_stmts),
                    ..
                } if self.block_always_exits(then) && self.block_always_exits(else_stmts) => {
                    return true;
                }
                StmtKind::Match { arms, .. }
                    if self.match_is_exhaustive(arms)
                        && arms.iter().all(|a| self.block_always_exits(&a.body)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn check_annotations(
        &self,
        annotations: &[Annotation],
        func_name: &str,
    ) -> Result<(), Diagnostic> {
        let mut seen_limit = false;
        let mut seen_allow = false;
        for ann in annotations {
            match ann.name.as_str() {
                "limit" => {
                    if seen_limit {
                        return Err(diag(
                            ann.span,
                            format!("duplicate '@limit' annotation on function '{}'", func_name),
                            "Combine `memory` and `steps` into a single `@limit(...)` annotation.",
                        ));
                    }
                    seen_limit = true;
                    if ann.args.is_empty() {
                        return Err(diag(
                            ann.span,
                            "'@limit()' must specify at least one of 'memory' or 'steps'",
                            "Example: `@limit(memory: 64MB, steps: 1_000_000)`.",
                        ));
                    }
                    let mut seen_mem = false;
                    let mut seen_steps = false;
                    for (kname, kspan, val, vspan) in &ann.args {
                        match kname.as_str() {
                            "memory" => {
                                if seen_mem {
                                    return Err(diag(
                                        *kspan,
                                        "duplicate 'memory' argument in '@limit'",
                                        "Specify `memory` only once.",
                                    ));
                                }
                                seen_mem = true;
                                match val {
                                    AnnValue::Size(n) if *n > 0 => {}
                                    AnnValue::Int(n) if *n > 0 => {}
                                    _ => {
                                        return Err(diag(
                                            *vspan,
                                            "'memory' limit must be a positive size or integer constant",
                                            "Use a positive value like `64MB`, `512KB`, or `4096B`.",
                                        ));
                                    }
                                }
                            }
                            "steps" => {
                                if seen_steps {
                                    return Err(diag(
                                        *kspan,
                                        "duplicate 'steps' argument in '@limit'",
                                        "Specify `steps` only once.",
                                    ));
                                }
                                seen_steps = true;
                                match val {
                                    AnnValue::Int(n) if *n > 0 => {}
                                    AnnValue::Size(_) => {
                                        return Err(diag(
                                            *vspan,
                                            "'steps' limit must be a plain positive integer, not a byte size",
                                            "Remove the unit suffix, e.g. `steps: 1_000_000`.",
                                        ));
                                    }
                                    _ => {
                                        return Err(diag(
                                            *vspan,
                                            "'steps' limit must be a positive integer constant",
                                            "Use a positive value like `steps: 100_000`.",
                                        ));
                                    }
                                }
                            }
                            other => {
                                return Err(diag(
                                    *kspan,
                                    format!("unknown '@limit' argument '{}'", other),
                                    "Only `memory` and `steps` are allowed inside `@limit(...)`.",
                                ));
                            }
                        }
                    }
                }
                "allow" => {
                    if seen_allow {
                        return Err(diag(
                            ann.span,
                            format!("duplicate '@allow' annotation on function '{}'", func_name),
                            "Combine permissions into a single `@allow(...)` annotation.",
                        ));
                    }
                    seen_allow = true;
                    if ann.args.is_empty() {
                        return Err(diag(
                            ann.span,
                            "'@allow()' must specify at least one permission",
                            "Example: `@allow(fs.read: \"data/\", net: false)`.",
                        ));
                    }
                    let mut seen_read = false;
                    let mut seen_write = false;
                    let mut seen_net = false;
                    for (kname, kspan, val, vspan) in &ann.args {
                        match kname.as_str() {
                            "fs.read" => {
                                if seen_read {
                                    return Err(diag(
                                        *kspan,
                                        "duplicate 'fs.read' argument in '@allow'",
                                        "Specify `fs.read` only once.",
                                    ));
                                }
                                seen_read = true;
                                match val {
                                    AnnValue::Bool(_) => {}
                                    AnnValue::Str(s) if !s.is_empty() => {}
                                    AnnValue::Str(_) => {
                                        return Err(diag(
                                            *vspan,
                                            "'fs.read' path prefix cannot be empty",
                                            "Use a folder like `\"data/\"` or a boolean `true`/`false`.",
                                        ));
                                    }
                                    _ => {
                                        return Err(diag(
                                            *vspan,
                                            "'fs.read' must be a path string or boolean",
                                            "Example: `fs.read: \"data/\"` or `fs.read: true`.",
                                        ));
                                    }
                                }
                            }
                            "fs.write" => {
                                if seen_write {
                                    return Err(diag(
                                        *kspan,
                                        "duplicate 'fs.write' argument in '@allow'",
                                        "Specify `fs.write` only once.",
                                    ));
                                }
                                seen_write = true;
                                match val {
                                    AnnValue::Bool(_) => {}
                                    AnnValue::Str(s) if !s.is_empty() => {}
                                    AnnValue::Str(_) => {
                                        return Err(diag(
                                            *vspan,
                                            "'fs.write' path prefix cannot be empty",
                                            "Use a folder like `\"out/\"` or a boolean `true`/`false`.",
                                        ));
                                    }
                                    _ => {
                                        return Err(diag(
                                            *vspan,
                                            "'fs.write' must be a path string or boolean",
                                            "Example: `fs.write: \"out/\"` or `fs.write: false`.",
                                        ));
                                    }
                                }
                            }
                            "net" => {
                                if seen_net {
                                    return Err(diag(
                                        *kspan,
                                        "duplicate 'net' argument in '@allow'",
                                        "Specify `net` only once.",
                                    ));
                                }
                                seen_net = true;
                                if !matches!(val, AnnValue::Bool(_)) {
                                    return Err(diag(
                                        *vspan,
                                        "'net' permission must be 'true' or 'false'",
                                        "Example: `net: false`.",
                                    ));
                                }
                            }
                            other => {
                                return Err(diag(
                                    *kspan,
                                    format!("unknown '@allow' argument '{}'", other),
                                    "Allowed keys are `fs.read`, `fs.write`, and `net`.",
                                ));
                            }
                        }
                    }
                }
                other => {
                    return Err(diag(
                        ann.span,
                        format!("unknown annotation '@{}'", other),
                        "Supported annotations are `@limit(...)` and `@allow(...)`.",
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_function(&mut self, f: &Function) -> Result<(), Diagnostic> {
        if self.synthetic_funcs.contains(&f.name) {
            return Ok(());
        }
        self.check_annotations(&f.annotations, &f.name)?;
        self.scopes.clear();
        self.scopes.push(HashMap::new());
        self.loop_depth = 0;
        for (name, ty, sp) in &f.params {
            if self.scopes.last().is_some_and(|sc| sc.contains_key(name)) {
                return Err(diag(
                    *sp,
                    format!("duplicate parameter '{}' in function '{}'", name, f.name),
                    "Give each parameter in a function a unique name.",
                ));
            }
            let resolved = self.resolve_type(ty, *sp)?;
            self.declare(
                name.clone(),
                Binding {
                    ty: resolved,
                    mutable: false,
                },
            );
        }
        let declared = match f.ret.as_ref() {
            Some(t) => Some(self.resolve_type(t, f.name_span)?),
            None => None,
        };
        let mut ctx = FnCtx {
            declared: declared.clone(),
            inferred: None,
            is_fallible: f.is_fallible,
        };
        self.cur_fn_fallible = f.is_fallible;
        self.cur_fn_declared = declared.clone();
        self.check_block(&f.body, &mut ctx)?;
        if let Some(ret_ty) = declared {
            if ret_ty != Type::None && !self.block_always_returns(&f.body) {
                return Err(diag(
                    f.name_span,
                    format!(
                        "function '{}' must return a value of type {} on all paths",
                        f.name,
                        ret_ty.display_name()
                    ),
                    "Add a `return` statement covering every branch of the function.",
                ));
            }
        }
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

    fn check_binding_decl(
        &mut self,
        name: &str,
        ann: Option<&TypeName>,
        expr: &Expr,
        mutable: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let expected = match ann {
            Some(tn) => Some(self.resolve_type(tn, span)?),
            None => None,
        };
        let t = self.check_expr_expect(expr, expected.as_ref())?;
        if matches!(t, Type::Fallible(_)) {
            return Err(diag(
                expr.span,
                format!("unhandled fallible value of type {}", t.display_name()),
                "Handle the error with `try`, `or <fallback>`, or `catch err { ... }`.",
            ));
        }
        if t == Type::None {
            return Err(diag(
                expr.span,
                "cannot bind a void value to a variable",
                "This expression does not produce a value.",
            ));
        }
        if let Some(exp) = &expected {
            if exp != &t {
                return Err(diag(
                    expr.span,
                    format!(
                        "type mismatch for '{}': expected {}, found {}",
                        name,
                        exp.display_name(),
                        t.display_name()
                    ),
                    "Change the initializer or the type annotation so they match.",
                ));
            }
        }
        if self.scopes.last().is_some_and(|sc| sc.contains_key(name)) {
            return Err(diag(
                span,
                format!("variable '{}' is already declared in this scope", name),
                "Use a different name, or assign to the existing variable.",
            ));
        }
        self.declare(name.to_string(), Binding { ty: t, mutable });
        Ok(())
    }

    fn check_stmt(&mut self, s: &Stmt, ctx: &mut FnCtx) -> Result<Option<Type>, Diagnostic> {
        match &s.kind {
            StmtKind::Let { name, ty, expr } => {
                self.check_binding_decl(name, ty.as_ref(), expr, false, s.span)?;
                Ok(None)
            }
            StmtKind::VarDecl { name, ty, expr } => {
                self.check_binding_decl(name, ty.as_ref(), expr, true, s.span)?;
                Ok(None)
            }
            StmtKind::Assign { name, expr } => {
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
                        "Use `var` instead of `let` if you need to reassign this variable name.",
                    ));
                }
                let bty = b.ty.clone();
                let t = self.check_expr_expect(expr, Some(&bty))?;
                if bty != t {
                    return Err(diag(
                        expr.span,
                        format!(
                            "cannot assign {} to variable '{}' of type {}",
                            t.display_name(),
                            name,
                            bty.display_name()
                        ),
                        "Make sure the new value has the same type as the variable.",
                    ));
                }
                Ok(None)
            }
            StmtKind::AssignPath { target, expr } => {
                // Allowed on both `let` and `var` bindings (and function parameters):
                // `let`/`var` only restricts reassigning the variable name itself.
                // Map write `m[k] = v` inserts/overwrites and is NOT fallible.
                let target_ty = if let ExprKind::Index { object, index } = &target.kind {
                    let ot = self.check_expr(object)?;
                    match ot {
                        Type::Map(kty, vty) => {
                            let it = self.check_expr_expect(index, Some(&kty))?;
                            if it != *kty {
                                return Err(diag(
                                    index.span,
                                    format!(
                                        "map key has type {}, expected {}",
                                        it.display_name(),
                                        kty.display_name()
                                    ),
                                    "Use a key matching the map's key type.",
                                ));
                            }
                            *vty
                        }
                        Type::Array(elem_ty) => {
                            let it = self.check_expr(index)?;
                            if it != Type::Int {
                                return Err(diag(
                                    index.span,
                                    format!(
                                        "array index must be an int, found {}",
                                        it.display_name()
                                    ),
                                    "Use an integer expression for the array index.",
                                ));
                            }
                            *elem_ty
                        }
                        other => {
                            return Err(diag(
                                target.span,
                                format!("cannot index into type {}", other.display_name()),
                                "Indexing `xs[i]` only works on arrays and maps.",
                            ));
                        }
                    }
                } else {
                    self.check_expr(target)?
                };
                let rhs_ty = self.check_expr_expect(expr, Some(&target_ty))?;
                if matches!(rhs_ty, Type::Fallible(_)) {
                    return Err(diag(
                        expr.span,
                        format!("unhandled fallible value of type {}", rhs_ty.display_name()),
                        "Handle the error with `try`, `or <fallback>`, or `catch err { ... }`.",
                    ));
                }
                if target_ty != rhs_ty {
                    return Err(diag(
                        expr.span,
                        format!(
                            "cannot assign {} to target of type {}",
                            rhs_ty.display_name(),
                            target_ty.display_name()
                        ),
                        "Make sure the assigned value matches the field or element type.",
                    ));
                }
                Ok(None)
            }
            StmtKind::ExprStmt { expr } => {
                let t = self.check_expr(expr)?;
                if matches!(t, Type::Fallible(_)) {
                    return Err(diag(
                        expr.span,
                        format!(
                            "unhandled error from expression of type {}",
                            t.display_name()
                        ),
                        "Handle the error with `try`, `or <fallback>`, or `catch err { ... }`.",
                    ));
                }
                Ok(None)
            }
            StmtKind::Match { expr, arms } => {
                let scrut_ty = self.check_expr(expr)?;
                if !matches!(
                    scrut_ty,
                    Type::Enum(_) | Type::Int | Type::String | Type::Bool
                ) {
                    return Err(diag(
                        expr.span,
                        format!("cannot match on type {}", scrut_ty.display_name()),
                        "Match works on enums, int, string, and bool values.",
                    ));
                }
                let mut has_wildcard = false;
                let mut covered_variants = HashSet::new();
                for arm in arms {
                    let mut arm_binding: Option<(String, Type, Span)> = None;
                    match &arm.pattern {
                        MatchPattern::Wildcard => {
                            has_wildcard = true;
                        }
                        MatchPattern::EnumVariant {
                            enum_name,
                            variant,
                            binding,
                        } => {
                            let Type::Enum(ref expected_enum) = scrut_ty else {
                                return Err(diag(
                                    arm.span,
                                    format!(
                                        "enum pattern '{enum_name}.{variant}' does not match type {}",
                                        scrut_ty.display_name()
                                    ),
                                    "Use a pattern matching the matched expression's type.",
                                ));
                            };
                            if enum_name != expected_enum {
                                return Err(diag(
                                    arm.span,
                                    format!(
                                        "pattern enum '{enum_name}' does not match expected enum '{expected_enum}'"
                                    ),
                                    format!("Use `{expected_enum}.<Variant>` here."),
                                ));
                            }
                            let Some((_, payload_ty)) = self
                                .enums
                                .get(enum_name)
                                .and_then(|vs| vs.iter().find(|(n, _)| n == variant))
                            else {
                                return Err(diag(
                                    arm.span,
                                    format!("enum '{enum_name}' has no variant '{variant}'"),
                                    "Check the variant name in the enum definition.",
                                ));
                            };
                            if let Some(bname) = binding {
                                match payload_ty {
                                    Some(pt) => {
                                        arm_binding = Some((bname.clone(), pt.clone(), arm.span));
                                    }
                                    None => {
                                        return Err(diag(
                                            arm.span,
                                            format!(
                                                "unit variant '{enum_name}.{variant}' has no payload to bind"
                                            ),
                                            format!("Remove `({bname})` from the pattern."),
                                        ));
                                    }
                                }
                            }
                            if !covered_variants.insert(variant.clone()) {
                                return Err(diag(
                                    arm.span,
                                    format!("duplicate match arm for '{enum_name}.{variant}'"),
                                    "Remove the duplicate arm.",
                                ));
                            }
                        }
                        MatchPattern::Int(_) if scrut_ty == Type::Int => {}
                        MatchPattern::Str(_) if scrut_ty == Type::String => {}
                        MatchPattern::Bool(_) if scrut_ty == Type::Bool => {}
                        _ => {
                            return Err(diag(
                                arm.span,
                                format!(
                                    "match pattern does not match type {}",
                                    scrut_ty.display_name()
                                ),
                                "Use a pattern of the same type or `_` as a wildcard.",
                            ));
                        }
                    }
                    self.push_scope();
                    if let Some((bname, bty, _bsp)) = arm_binding {
                        self.declare(
                            bname,
                            Binding {
                                ty: bty,
                                mutable: false,
                            },
                        );
                    }
                    for st in &arm.body {
                        self.check_stmt(st, ctx)?;
                    }
                    self.pop_scope();
                }
                if let Type::Enum(ref ename) = scrut_ty {
                    if !has_wildcard {
                        if let Some(all_variants) = self.enums.get(ename) {
                            let missing: Vec<&str> = all_variants
                                .iter()
                                .filter(|(v, _)| !covered_variants.contains(v))
                                .map(|(v, _)| v.as_str())
                                .collect();
                            if !missing.is_empty() {
                                return Err(diag(
                                    s.span,
                                    format!(
                                        "non-exhaustive match on '{ename}': missing {}",
                                        missing.join(", ")
                                    ),
                                    "Handle all variants or add a `_ => ...` wildcard arm.",
                                ));
                            }
                        }
                    }
                }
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
                        format!("'if' condition must be a bool, found {}", ct.display_name()),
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
                                    a.display_name(),
                                    b.display_name()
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
                        format!(
                            "'while' condition must be a bool, found {}",
                            ct.display_name()
                        ),
                        "Use a comparison like `i < 10`.",
                    ));
                }
                self.loop_depth += 1;
                let res = self.check_block(body, ctx);
                self.loop_depth -= 1;
                res?;
                Ok(None)
            }
            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                let it = self.check_expr(iterable)?;
                let elem_ty = match it {
                    Type::Array(elem) => *elem,
                    Type::Map(k, _) => *k,
                    other => {
                        return Err(diag(
                            iterable.span,
                            format!(
                                "'for-in' expects an array or map, found {}",
                                other.display_name()
                            ),
                            "Loop over an array or map value like `for x in items { ... }`.",
                        ));
                    }
                };
                self.push_scope();
                self.declare(
                    var_name.clone(),
                    Binding {
                        ty: elem_ty,
                        mutable: false,
                    },
                );
                self.loop_depth += 1;
                for st in body {
                    if let Err(e) = self.check_stmt(st, ctx) {
                        self.loop_depth -= 1;
                        self.pop_scope();
                        return Err(e);
                    }
                }
                self.loop_depth -= 1;
                self.pop_scope();
                Ok(None)
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    return Err(diag(
                        s.span,
                        "cannot use 'break' outside of a loop",
                        "Use 'break' only inside a `while` or `for-in` loop.",
                    ));
                }
                Ok(None)
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(diag(
                        s.span,
                        "cannot use 'continue' outside of a loop",
                        "Use 'continue' only inside a `while` or `for-in` loop.",
                    ));
                }
                Ok(None)
            }
            StmtKind::Fail { expr } => {
                if !ctx.is_fallible {
                    return Err(diag(
                        s.span,
                        "cannot use 'fail' inside a non-fallible function",
                        "Mark this function's return type with `!` (for example `-> int !` or `-> !`).",
                    ));
                }
                let et = self.check_expr(expr)?;
                if et != Type::String {
                    return Err(diag(
                        expr.span,
                        format!(
                            "'fail' expects a string message, found {}",
                            et.display_name()
                        ),
                        "Pass a string describing the error, like `fail \"something went wrong\"`.",
                    ));
                }
                Ok(None)
            }
            StmtKind::Return { expr } => {
                let expected = ctx.declared.as_ref().or(ctx.inferred.as_ref()).cloned();
                let t = if let Some(e) = expr {
                    self.check_expr_expect(e, expected.as_ref())?
                } else {
                    Type::None
                };
                if let Some(declared) = &ctx.declared {
                    if &t != declared {
                        return Err(diag(
                            s.span,
                            format!(
                                "return type mismatch: expected {}, found {}",
                                declared.display_name(),
                                t.display_name()
                            ),
                            "Make the returned value match the function's declared return type.",
                        ));
                    }
                } else if let Some(inf) = &ctx.inferred {
                    if inf != &t {
                        return Err(diag(
                            s.span,
                            format!(
                                "return type mismatch: expected {}, found {}",
                                inf.display_name(),
                                t.display_name()
                            ),
                            "All return statements in a function must return the same type.",
                        ));
                    }
                } else {
                    ctx.inferred = Some(t.clone());
                }
                Ok(Some(t))
            }
        }
    }

    fn check_expr(&mut self, e: &Expr) -> Result<Type, Diagnostic> {
        self.check_expr_expect(e, None)
    }

    fn check_expr_expect(&mut self, e: &Expr, expected: Option<&Type>) -> Result<Type, Diagnostic> {
        match &e.kind {
            ExprKind::Int(_) => Ok(Type::Int),
            ExprKind::Float(_) => Ok(Type::Float),
            ExprKind::Str(_) => Ok(Type::String),
            ExprKind::Bool(_) => Ok(Type::Bool),
            ExprKind::Var(name) => {
                if let Some(b) = self.lookup(name) {
                    return Ok(b.ty.clone());
                }
                Err(diag(
                    e.span,
                    format!("unknown variable '{}'", name),
                    "Declare it with `let` or `var` before using it.",
                ))
            }
            ExprKind::StructLit { name, fields } => {
                if !self.structs.contains_key(name) {
                    return Err(diag(
                        e.span,
                        format!("unknown struct '{}'", name),
                        "Define this struct with `struct Name { ... }` or check the spelling.",
                    ));
                }
                let expected_fields: HashMap<String, Type> = self.structs[name]
                    .fields
                    .iter()
                    .map(|(k, (t, _))| (k.clone(), t.clone()))
                    .collect();
                let order = self.structs[name].order.clone();
                let mut seen = HashSet::new();
                for (fname, fexpr, fspan) in fields {
                    if !seen.insert(fname.clone()) {
                        return Err(diag(
                            *fspan,
                            format!("duplicate field '{}' in struct '{}' literal", fname, name),
                            "Specify each field only once.",
                        ));
                    }
                    let Some(expected_ty) = expected_fields.get(fname) else {
                        return Err(diag(
                            *fspan,
                            format!("struct '{}' has no field '{}'", name, fname),
                            "Check the field name in the struct definition.",
                        ));
                    };
                    let got_ty = self.check_expr_expect(fexpr, Some(expected_ty))?;
                    if &got_ty != expected_ty {
                        return Err(diag(
                            fexpr.span,
                            format!(
                                "field '{}' of struct '{}' has type {}, found {}",
                                fname,
                                name,
                                expected_ty.display_name(),
                                got_ty.display_name()
                            ),
                            "Pass a value matching the field's declared type.",
                        ));
                    }
                }
                let missing: Vec<String> =
                    order.into_iter().filter(|f| !seen.contains(f)).collect();
                if !missing.is_empty() {
                    return Err(diag(
                        e.span,
                        format!(
                            "missing field(s) in struct '{}' literal: {}",
                            name,
                            missing.join(", ")
                        ),
                        "Provide a value for every field of the struct.",
                    ));
                }
                Ok(Type::Struct(name.clone()))
            }
            ExprKind::ArrayLit { elements } => {
                if elements.is_empty() {
                    if let Some(Type::Array(inner)) = expected {
                        return Ok(Type::Array(inner.clone()));
                    }
                    return Err(diag(
                        e.span,
                        "cannot infer type of empty array '[]'",
                        "Add a type annotation, like `let xs: [int] = []`.",
                    ));
                }
                let expected_elem = match expected {
                    Some(Type::Array(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                let elem_ty = match expected_elem {
                    Some(exp) => {
                        let t0 = self.check_expr_expect(&elements[0], Some(exp))?;
                        if &t0 != exp {
                            return Err(diag(
                                elements[0].span,
                                format!(
                                    "array element has type {}, expected {}",
                                    t0.display_name(),
                                    exp.display_name()
                                ),
                                "All elements in an array must have the same type.",
                            ));
                        }
                        exp.clone()
                    }
                    None => {
                        let t0 = self.check_expr(&elements[0])?;
                        if t0 == Type::None {
                            return Err(diag(
                                elements[0].span,
                                "cannot store a void value in an array",
                                "Each array element must produce a value.",
                            ));
                        }
                        t0
                    }
                };
                for elem in &elements[1..] {
                    let t = self.check_expr_expect(elem, Some(&elem_ty))?;
                    if t != elem_ty {
                        return Err(diag(
                            elem.span,
                            format!(
                                "array element has type {}, expected {}",
                                t.display_name(),
                                elem_ty.display_name()
                            ),
                            "All elements in an array must have the same type.",
                        ));
                    }
                }
                Ok(Type::Array(Box::new(elem_ty)))
            }
            ExprKind::Field { object, name } => {
                if let ExprKind::Var(enum_name) = &object.kind {
                    if let Some(variants) = self.enums.get(enum_name) {
                        let Some((_, payload_ty)) = variants.iter().find(|(n, _)| n == name) else {
                            return Err(diag(
                                e.span,
                                format!("enum '{}' has no variant '{}'", enum_name, name),
                                "Check the variant name in the enum definition.",
                            ));
                        };
                        if payload_ty.is_some() {
                            return Err(diag(
                                e.span,
                                format!(
                                    "variant '{}.{}' requires a payload argument",
                                    enum_name, name
                                ),
                                format!("Call it like `{}.{}(value)`.", enum_name, name),
                            ));
                        }
                        return Ok(Type::Enum(enum_name.clone()));
                    }
                }
                let ot = self.check_expr(object)?;
                let Type::Struct(sname) = ot else {
                    return Err(diag(
                        e.span,
                        format!(
                            "cannot access field '{}' on non-struct type {}",
                            name,
                            ot.display_name()
                        ),
                        "Field access `.name` only works on struct values.",
                    ));
                };
                let Some(info) = self.structs.get(&sname) else {
                    return Err(diag(
                        e.span,
                        format!("unknown struct '{}'", sname),
                        "Define this struct before accessing its fields.",
                    ));
                };
                let Some((fty, _)) = info.fields.get(name) else {
                    return Err(diag(
                        e.span,
                        format!("struct '{}' has no field '{}'", sname, name),
                        "Check the field name in the struct definition.",
                    ));
                };
                Ok(fty.clone())
            }
            ExprKind::MapLit { entries } => {
                if entries.is_empty() {
                    if let Some(Type::Map(k, v)) = expected {
                        return Ok(Type::Map(k.clone(), v.clone()));
                    }
                    return Err(diag(
                        e.span,
                        "cannot infer type of empty map '{}'",
                        "Add a type annotation, like `let m: map[string, int] = {}`.",
                    ));
                }
                let (exp_k, exp_v) = match expected {
                    Some(Type::Map(k, v)) => (Some(k.as_ref()), Some(v.as_ref())),
                    _ => (None, None),
                };
                let (k0_expr, v0_expr) = &entries[0];
                let kt = match exp_k {
                    Some(ek) => {
                        let got = self.check_expr_expect(k0_expr, Some(ek))?;
                        if &got != ek {
                            return Err(diag(
                                k0_expr.span,
                                format!(
                                    "map key has type {}, expected {}",
                                    got.display_name(),
                                    ek.display_name()
                                ),
                                "All keys in a map must have the same type.",
                            ));
                        }
                        ek.clone()
                    }
                    None => self.check_expr(k0_expr)?,
                };
                if !Self::is_valid_map_key(&kt) {
                    return Err(diag(
                        k0_expr.span,
                        format!("type {} cannot be used as a map key", kt.display_name()),
                        "Map keys must be int, bool, or string.",
                    ));
                }
                let vt = match exp_v {
                    Some(ev) => {
                        let got = self.check_expr_expect(v0_expr, Some(ev))?;
                        if &got != ev {
                            return Err(diag(
                                v0_expr.span,
                                format!(
                                    "map value has type {}, expected {}",
                                    got.display_name(),
                                    ev.display_name()
                                ),
                                "All values in a map must have the same type.",
                            ));
                        }
                        ev.clone()
                    }
                    None => {
                        let got = self.check_expr(v0_expr)?;
                        if got == Type::None || matches!(got, Type::Fallible(_)) {
                            return Err(diag(
                                v0_expr.span,
                                format!("cannot store {} in a map", got.display_name()),
                                "Map values must be plain non-void values.",
                            ));
                        }
                        got
                    }
                };
                for (ke, ve) in &entries[1..] {
                    let got_k = self.check_expr_expect(ke, Some(&kt))?;
                    if got_k != kt {
                        return Err(diag(
                            ke.span,
                            format!(
                                "map key has type {}, expected {}",
                                got_k.display_name(),
                                kt.display_name()
                            ),
                            "All keys in a map must have the same type.",
                        ));
                    }
                    let got_v = self.check_expr_expect(ve, Some(&vt))?;
                    if got_v != vt {
                        return Err(diag(
                            ve.span,
                            format!(
                                "map value has type {}, expected {}",
                                got_v.display_name(),
                                vt.display_name()
                            ),
                            "All values in a map must have the same type.",
                        ));
                    }
                }
                Ok(Type::Map(Box::new(kt), Box::new(vt)))
            }
            ExprKind::Index { object, index } => {
                let ot = self.check_expr(object)?;
                match ot {
                    Type::Array(elem_ty) => {
                        let it = self.check_expr(index)?;
                        if it != Type::Int {
                            return Err(diag(
                                index.span,
                                format!("array index must be an int, found {}", it.display_name()),
                                "Use an integer expression for the array index.",
                            ));
                        }
                        Ok(*elem_ty)
                    }
                    Type::Map(kty, vty) => {
                        let it = self.check_expr_expect(index, Some(&kty))?;
                        if it != *kty {
                            return Err(diag(
                                index.span,
                                format!(
                                    "map key has type {}, expected {}",
                                    it.display_name(),
                                    kty.display_name()
                                ),
                                "Use a key matching the map's key type.",
                            ));
                        }
                        // Missing key is explicit and must be handled with try / or / catch.
                        Ok(Type::Fallible(vty))
                    }
                    other => Err(diag(
                        e.span,
                        format!("cannot index into non-array type {}", other.display_name()),
                        "Indexing `xs[i]` only works on arrays and maps.",
                    )),
                }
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
                                format!("'-' expects a number, found {}", t.display_name()),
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
                                format!("'!' expects a bool, found {}", t.display_name()),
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
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                "Use matching types on both sides of '+'.",
                            ))
                        }
                    }
                    BinOp::Rem => {
                        if lt == Type::Int && rt == Type::Int {
                            Ok(Type::Int)
                        } else {
                            Err(diag(
                                e.span,
                                format!(
                                    "operator '%' requires two ints, found {} and {}",
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                "Use '%' only with integer values.",
                            ))
                        }
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div => {
                        if (lt == Type::Int && rt == Type::Int)
                            || (lt == Type::Float && rt == Type::Float)
                        {
                            Ok(lt)
                        } else {
                            Err(diag(
                                e.span,
                                format!(
                                    "arithmetic operator requires two ints or two floats, found {} and {}",
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                "Use matching numeric types on both sides.",
                            ))
                        }
                    }
                    BinOp::Eq | BinOp::Ne => {
                        if lt != rt {
                            return Err(diag(
                                e.span,
                                format!(
                                    "cannot compare {} and {}",
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                "Compare values of the same type.",
                            ));
                        }
                        if matches!(
                            lt,
                            Type::Struct(_) | Type::Array(_) | Type::Map(_, _) | Type::Json
                        ) {
                            return Err(diag(
                                e.span,
                                format!(
                                    "cannot compare {} values with '==' or '!='",
                                    lt.display_name()
                                ),
                                "Compare individual fields or elements instead.",
                            ));
                        }
                        Ok(Type::Bool)
                    }
                    BinOp::And | BinOp::Or => {
                        if lt == Type::Bool && rt == Type::Bool {
                            Ok(Type::Bool)
                        } else {
                            Err(diag(
                                e.span,
                                format!(
                                    "logical operator requires two bools, found {} and {}",
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                "Use bool expressions on both sides of `&&` and `||`.",
                            ))
                        }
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
                                    lt.display_name(),
                                    rt.display_name()
                                ),
                                "Compare numbers of the same type.",
                            ))
                        }
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                // Payload enum variant constructor: `Option[int].Some(42)`
                if let ExprKind::Field {
                    object,
                    name: variant_name,
                } = &callee.kind
                {
                    if let ExprKind::Var(enum_name) = &object.kind {
                        if let Some(variants) = self.enums.get(enum_name).cloned() {
                            let Some((_, payload_ty)) =
                                variants.iter().find(|(n, _)| n == variant_name)
                            else {
                                return Err(diag(
                                    callee.span,
                                    format!(
                                        "enum '{}' has no variant '{}'",
                                        enum_name, variant_name
                                    ),
                                    "Check the variant name in the enum definition.",
                                ));
                            };
                            let Some(expected_ty) = payload_ty else {
                                return Err(diag(
                                    callee.span,
                                    format!(
                                        "unit variant '{}.{}' does not take any arguments",
                                        enum_name, variant_name
                                    ),
                                    format!(
                                        "Use `{}.{}` without parentheses.",
                                        enum_name, variant_name
                                    ),
                                ));
                            };
                            if args.len() != 1 {
                                return Err(diag(
                                    e.span,
                                    format!(
                                        "variant '{}.{}' expects 1 argument, found {}",
                                        enum_name,
                                        variant_name,
                                        args.len()
                                    ),
                                    format!("Pass a value of type {}.", expected_ty.display_name()),
                                ));
                            }
                            let got = self.check_expr_expect(&args[0], Some(expected_ty))?;
                            if &got != expected_ty {
                                return Err(diag(
                                    args[0].span,
                                    format!(
                                        "variant '{}.{}' expects payload {}, found {}",
                                        enum_name,
                                        variant_name,
                                        expected_ty.display_name(),
                                        got.display_name()
                                    ),
                                    format!("Pass a value of type {}.", expected_ty.display_name()),
                                ));
                            }
                            return Ok(Type::Enum(enum_name.clone()));
                        }
                    }
                }
                if let ExprKind::Field {
                    object,
                    name: method_name,
                } = &callee.kind
                {
                    let obj_ty = self.check_expr(object)?;
                    let type_prefix = match &obj_ty {
                        Type::Struct(sn) => Some(sn.clone()),
                        Type::Enum(en) => Some(en.clone()),
                        _ => None,
                    };
                    if let Some(prefix) = type_prefix {
                        let mangled = format!("{prefix}__{method_name}");
                        if let Some(f) = self.funcs.get(&mangled).cloned() {
                            if args.len() + 1 != f.params.len() {
                                return Err(diag(
                                    e.span,
                                    format!(
                                        "method '{prefix}.{method_name}' expects {} argument(s), found {}",
                                        f.params.len().saturating_sub(1),
                                        args.len()
                                    ),
                                    format!(
                                        "Call it with {} argument(s).",
                                        f.params.len().saturating_sub(1)
                                    ),
                                ));
                            }
                            let self_pt = self.resolve_type(&f.params[0].1, f.params[0].2)?;
                            if obj_ty != self_pt {
                                return Err(diag(
                                    object.span,
                                    format!(
                                        "receiver type mismatch for '{prefix}.{method_name}': expected {}, found {}",
                                        self_pt.display_name(),
                                        obj_ty.display_name()
                                    ),
                                    "Pass a matching receiver value.",
                                ));
                            }
                            for (i, arg) in args.iter().enumerate() {
                                let pt =
                                    self.resolve_type(&f.params[i + 1].1, f.params[i + 1].2)?;
                                let at = self.check_expr_expect(arg, Some(&pt))?;
                                if at != pt {
                                    return Err(diag(
                                        arg.span,
                                        format!(
                                            "argument {} to '{prefix}.{method_name}' has type {}, expected {}",
                                            i + 1,
                                            at.display_name(),
                                            pt.display_name()
                                        ),
                                        "Pass a value of the expected type.",
                                    ));
                                }
                            }
                            let base = match f.ret.as_ref() {
                                Some(t) => self.resolve_type(t, f.name_span)?,
                                None => Type::None,
                            };
                            return Ok(if f.is_fallible {
                                Type::Fallible(Box::new(base))
                            } else {
                                base
                            });
                        }
                        return Err(diag(
                            callee.span,
                            format!("type '{prefix}' has no method '{method_name}'"),
                            format!("Add `fun {method_name}(self: {prefix}, ...)` inside `impl {prefix} {{ ... }}`."),
                        ));
                    }
                    return Err(diag(
                        callee.span,
                        format!(
                            "cannot call method '{method_name}' on type {}",
                            obj_ty.display_name()
                        ),
                        "Methods are supported on struct and enum values.",
                    ));
                }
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
                if name == "reduce" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'reduce' expects 3 arguments, found {}", args.len()),
                            "Call it like `reduce(items, init, fun(acc: A, x: T) -> A { return ... })`.",
                        ));
                    }
                    let arr_ty = self.check_expr(&args[0])?;
                    let Type::Array(elem_ty) = arr_ty else {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'reduce' expects an array as the first argument, found {}",
                                arr_ty.display_name()
                            ),
                            "Pass an array like `[1, 2, 3]`.",
                        ));
                    };
                    let init_ty = self.check_expr(&args[1])?;
                    let ret_ty = match &args[2].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            if params.len() != 2 {
                                return Err(diag(
                                    args[2].span,
                                    format!(
                                        "callback for 'reduce' must take 2 parameters, found {}",
                                        params.len()
                                    ),
                                    "Write `fun(acc: A, x: T) -> A { return ... }`.",
                                ));
                            }
                            let acc_pt = self.resolve_type(&params[0].1, params[0].2)?;
                            let elem_pt = self.resolve_type(&params[1].1, params[1].2)?;
                            if acc_pt != init_ty {
                                return Err(diag(
                                    params[0].2,
                                    format!(
                                        "accumulator parameter has type {}, expected {}",
                                        acc_pt.display_name(),
                                        init_ty.display_name()
                                    ),
                                    "Match the initial value's type.",
                                ));
                            }
                            if elem_pt != *elem_ty {
                                return Err(diag(
                                    params[1].2,
                                    format!(
                                        "element parameter has type {}, expected {}",
                                        elem_pt.display_name(),
                                        elem_ty.display_name()
                                    ),
                                    "Match the array element type.",
                                ));
                            }
                            let declared_ret = match ret.as_ref() {
                                Some(t) => self.resolve_type(t, args[2].span)?,
                                None => {
                                    return Err(diag(
                                        args[2].span,
                                        "callback for 'reduce' must declare a return type",
                                        "Add `-> A` before `{`.",
                                    ));
                                }
                            };
                            if declared_ret != init_ty {
                                return Err(diag(
                                    args[2].span,
                                    format!(
                                        "'reduce' callback must return {}, found {}",
                                        init_ty.display_name(),
                                        declared_ret.display_name()
                                    ),
                                    "Return the same type as the initial accumulator.",
                                ));
                            }
                            let saved_decl = self.cur_fn_declared.clone();
                            let saved_fall = self.cur_fn_fallible;
                            self.cur_fn_declared = Some(declared_ret.clone());
                            self.cur_fn_fallible = false;
                            self.push_scope();
                            self.declare(
                                params[0].0.clone(),
                                Binding {
                                    ty: acc_pt,
                                    mutable: false,
                                },
                            );
                            self.declare(
                                params[1].0.clone(),
                                Binding {
                                    ty: elem_pt,
                                    mutable: false,
                                },
                            );
                            let mut lctx = FnCtx {
                                declared: Some(declared_ret.clone()),
                                inferred: None,
                                is_fallible: false,
                            };
                            for st in body {
                                if let Err(err) = self.check_stmt(st, &mut lctx) {
                                    self.pop_scope();
                                    self.cur_fn_declared = saved_decl;
                                    self.cur_fn_fallible = saved_fall;
                                    return Err(err);
                                }
                            }
                            self.pop_scope();
                            self.cur_fn_declared = saved_decl;
                            self.cur_fn_fallible = saved_fall;
                            if !self.block_always_returns(body) {
                                return Err(diag(
                                    args[2].span,
                                    format!(
                                        "callback for 'reduce' must return {} on all paths",
                                        declared_ret.display_name()
                                    ),
                                    "Add a `return` statement on every branch.",
                                ));
                            }
                            declared_ret
                        }
                        ExprKind::Var(fn_name) => {
                            let f = self.funcs.get(fn_name).cloned().ok_or_else(|| {
                                diag(
                                    args[2].span,
                                    format!("unknown function '{fn_name}' passed to 'reduce'"),
                                    "Pass a defined 2-argument function or an inline `fun(acc: A, x: T) -> A { ... }`.",
                                )
                            })?;
                            if f.is_fallible || f.params.len() != 2 {
                                return Err(diag(
                                    args[2].span,
                                    format!("callback '{fn_name}' for 'reduce' must be non-fallible with 2 parameters"),
                                    "Write `fun step(acc: A, x: T) -> A { ... }`.",
                                ));
                            }
                            let acc_pt = self.resolve_type(&f.params[0].1, f.params[0].2)?;
                            let elem_pt = self.resolve_type(&f.params[1].1, f.params[1].2)?;
                            if acc_pt != init_ty || elem_pt != *elem_ty {
                                return Err(diag(
                                    args[2].span,
                                    format!(
                                        "callback '{fn_name}' expects ({}, {}), got ({}, {})",
                                        acc_pt.display_name(),
                                        elem_pt.display_name(),
                                        init_ty.display_name(),
                                        elem_ty.display_name()
                                    ),
                                    "Match the accumulator and array element types.",
                                ));
                            }
                            let r = match f.ret.as_ref() {
                                Some(t) => self.resolve_type(t, f.name_span)?,
                                None => Type::None,
                            };
                            if r != init_ty {
                                return Err(diag(
                                    args[2].span,
                                    format!(
                                        "'reduce' callback '{fn_name}' must return {}, found {}",
                                        init_ty.display_name(),
                                        r.display_name()
                                    ),
                                    "Return the same type as the initial accumulator.",
                                ));
                            }
                            r
                        }
                        _ => {
                            return Err(diag(
                                args[2].span,
                                "'reduce' expects a function name or inline `fun(acc: A, x: T) -> A { ... }`",
                                "Example: `reduce(xs, 0, fun(acc: int, x: int) -> int { return acc + x })`.",
                            ));
                        }
                    };
                    return Ok(ret_ty);
                }
                if name == "map" || name == "filter" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 2 arguments, found {}", args.len()),
                            format!("Call it like `{name}(items, fun(x: T) -> R {{ ... }})`."),
                        ));
                    }
                    let arr_ty = self.check_expr(&args[0])?;
                    let Type::Array(elem_ty) = arr_ty else {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'{name}' expects an array as the first argument, found {}",
                                arr_ty.display_name()
                            ),
                            "Pass an array like `[1, 2, 3]`.",
                        ));
                    };
                    let ret_ty = match &args[1].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            if params.len() != 1 {
                                return Err(diag(
                                    args[1].span,
                                    format!(
                                        "callback for '{name}' must take 1 parameter, found {}",
                                        params.len()
                                    ),
                                    "Write `fun(x: T) -> R { return ... }`.",
                                ));
                            }
                            let pt = self.resolve_type(&params[0].1, params[0].2)?;
                            if pt != *elem_ty {
                                return Err(diag(
                                    params[0].2,
                                    format!(
                                        "callback parameter has type {}, expected {}",
                                        pt.display_name(),
                                        elem_ty.display_name()
                                    ),
                                    "Match the array element type.",
                                ));
                            }
                            let declared_ret = match ret.as_ref() {
                                Some(t) => self.resolve_type(t, args[1].span)?,
                                None => {
                                    return Err(diag(
                                        args[1].span,
                                        format!("callback for '{name}' must declare a return type"),
                                        "Add `-> R` before `{`, e.g. `fun(x: int) -> int { return x * 2 }`.",
                                    ));
                                }
                            };
                            let saved_decl = self.cur_fn_declared.clone();
                            let saved_fall = self.cur_fn_fallible;
                            self.cur_fn_declared = Some(declared_ret.clone());
                            self.cur_fn_fallible = false;
                            self.push_scope();
                            self.declare(
                                params[0].0.clone(),
                                Binding {
                                    ty: pt,
                                    mutable: false,
                                },
                            );
                            let mut lctx = FnCtx {
                                declared: Some(declared_ret.clone()),
                                inferred: None,
                                is_fallible: false,
                            };
                            for st in body {
                                if let Err(err) = self.check_stmt(st, &mut lctx) {
                                    self.pop_scope();
                                    self.cur_fn_declared = saved_decl;
                                    self.cur_fn_fallible = saved_fall;
                                    return Err(err);
                                }
                            }
                            self.pop_scope();
                            self.cur_fn_declared = saved_decl;
                            self.cur_fn_fallible = saved_fall;
                            if !self.block_always_returns(body) {
                                return Err(diag(
                                    args[1].span,
                                    format!(
                                        "callback for '{name}' must return {} on all paths",
                                        declared_ret.display_name()
                                    ),
                                    "Add a `return` statement on every branch.",
                                ));
                            }
                            declared_ret
                        }
                        ExprKind::Var(fn_name) => {
                            let f = self.funcs.get(fn_name).cloned().ok_or_else(|| {
                                diag(
                                    args[1].span,
                                    format!("unknown function '{fn_name}' passed to '{name}'"),
                                    "Pass a defined function name or an inline `fun(x: T) -> R { ... }`.",
                                )
                            })?;
                            if f.is_fallible {
                                return Err(diag(
                                    args[1].span,
                                    format!("callback '{fn_name}' cannot be fallible"),
                                    "Use a non-fallible function returning `R`.",
                                ));
                            }
                            if f.params.len() != 1 {
                                return Err(diag(
                                    args[1].span,
                                    format!(
                                        "callback '{fn_name}' must take 1 parameter, found {}",
                                        f.params.len()
                                    ),
                                    "Pass a 1-argument function.",
                                ));
                            }
                            let pt = self.resolve_type(&f.params[0].1, f.params[0].2)?;
                            if pt != *elem_ty {
                                return Err(diag(
                                    args[1].span,
                                    format!(
                                        "callback '{fn_name}' expects {}, but array holds {}",
                                        pt.display_name(),
                                        elem_ty.display_name()
                                    ),
                                    "Match the callback parameter type to the array element type.",
                                ));
                            }
                            match f.ret.as_ref() {
                                Some(t) => self.resolve_type(t, f.name_span)?,
                                None => Type::None,
                            }
                        }
                        _ => {
                            return Err(diag(
                                args[1].span,
                                format!("'{name}' expects a function name or inline `fun(...)` callback"),
                                "Example: `map(xs, fun(x: int) -> int { return x * 2 })`.",
                            ));
                        }
                    };
                    if name == "filter" {
                        if ret_ty != Type::Bool {
                            return Err(diag(
                                args[1].span,
                                format!(
                                    "'filter' callback must return bool, found {}",
                                    ret_ty.display_name()
                                ),
                                "Return `true` to keep the element or `false` to skip it.",
                            ));
                        }
                        return Ok(Type::Array(elem_ty));
                    }
                    if ret_ty == Type::None {
                        return Err(diag(
                            args[1].span,
                            "'map' callback must return a value, not void",
                            "Declare a return type like `-> int` and return a value.",
                        ));
                    }
                    return Ok(Type::Array(Box::new(ret_ty)));
                }
                if name == "say" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'say' expects 1 argument, found {}", args.len()),
                            "Call it like `say(value)`.",
                        ));
                    }
                    let at = self.check_expr(&args[0])?;
                    if at == Type::None {
                        return Err(diag(
                            args[0].span,
                            "cannot pass a void value to 'say'",
                            "Pass a value like an int, string, struct, or array.",
                        ));
                    }
                    if matches!(at, Type::Fallible(_)) {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "cannot pass unhandled fallible value ({}) to 'say'",
                                at.display_name()
                            ),
                            "Unwrap the value first with `try`, `or`, or `catch`.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "len" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'len' expects 1 argument, found {}", args.len()),
                            "Call it like `len(items)`.",
                        ));
                    }
                    let at = self.check_expr(&args[0])?;
                    if !matches!(at, Type::Array(_) | Type::Map(_, _) | Type::String) {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'len' expects an array, map, or string, found {}",
                                at.display_name()
                            ),
                            "Pass an array, map, or string value to `len(...)`.",
                        ));
                    }
                    return Ok(Type::Int);
                }
                if name == "has" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'has' expects 2 arguments, found {}", args.len()),
                            "Call it like `has(map, key)`.",
                        ));
                    }
                    let mt = self.check_expr(&args[0])?;
                    let Type::Map(kty, _) = mt else {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "first argument to 'has' must be a map, found {}",
                                mt.display_name()
                            ),
                            "Call it like `has(map, key)`.",
                        ));
                    };
                    let kt = self.check_expr_expect(&args[1], Some(&kty))?;
                    if kt != *kty {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "map key has type {}, expected {}",
                                kt.display_name(),
                                kty.display_name()
                            ),
                            "Pass a key matching the map's key type.",
                        ));
                    }
                    return Ok(Type::Bool);
                }
                if name == "remove" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'remove' expects 2 arguments, found {}", args.len()),
                            "Call it like `remove(map, key)`.",
                        ));
                    }
                    let mt = self.check_expr(&args[0])?;
                    let Type::Map(kty, _) = mt else {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "first argument to 'remove' must be a map, found {}",
                                mt.display_name()
                            ),
                            "Call it like `remove(map, key)`.",
                        ));
                    };
                    let kt = self.check_expr_expect(&args[1], Some(&kty))?;
                    if kt != *kty {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "map key has type {}, expected {}",
                                kt.display_name(),
                                kty.display_name()
                            ),
                            "Pass a key matching the map's key type.",
                        ));
                    }
                    return Ok(Type::Bool);
                }
                if name == "keys" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'keys' expects 1 argument, found {}", args.len()),
                            "Call it like `keys(map)`.",
                        ));
                    }
                    let mt = self.check_expr(&args[0])?;
                    let Type::Map(kty, _) = mt else {
                        return Err(diag(
                            args[0].span,
                            format!("'keys' expects a map, found {}", mt.display_name()),
                            "Pass a map value to `keys(...)`.",
                        ));
                    };
                    return Ok(Type::Array(kty));
                }
                if name == "trim" || name == "to_upper" || name == "to_lower" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(text)`."),
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects a string, found {}", ty.display_name()),
                            format!("Pass a string value to `{name}(...)`."),
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "contains" || name == "starts_with" || name == "ends_with" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 2 arguments, found {}", args.len()),
                            format!("Call it like `{name}(text, part)`."),
                        ));
                    }
                    for arg in args {
                        let ty = self.check_expr(arg)?;
                        if ty != Type::String {
                            return Err(diag(
                                arg.span,
                                format!("'{name}' expects strings, found {}", ty.display_name()),
                                format!("Call it like `{name}(text, part)`."),
                            ));
                        }
                    }
                    return Ok(Type::Bool);
                }
                if name == "substr" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'substr' expects 3 arguments, found {}", args.len()),
                            "Call it like `substr(text, start, count)`.",
                        ));
                    }
                    let s_ty = self.check_expr(&args[0])?;
                    if s_ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "first argument to 'substr' must be string, found {}",
                                s_ty.display_name()
                            ),
                            "Call it like `substr(text, start, count)`.",
                        ));
                    }
                    for arg in &args[1..] {
                        let ty = self.check_expr(arg)?;
                        if ty != Type::Int {
                            return Err(diag(
                                arg.span,
                                format!(
                                    "'substr' start and count must be int, found {}",
                                    ty.display_name()
                                ),
                                "Pass integer character offsets to `substr(text, start, count)`.",
                            ));
                        }
                    }
                    return Ok(Type::String);
                }
                if name == "split" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'split' expects 2 arguments, found {}", args.len()),
                            "Call it like `split(text, sep)`.",
                        ));
                    }
                    for arg in args {
                        let ty = self.check_expr(arg)?;
                        if ty != Type::String {
                            return Err(diag(
                                arg.span,
                                format!("'split' expects strings, found {}", ty.display_name()),
                                "Call it like `split(text, sep)`.",
                            ));
                        }
                    }
                    return Ok(Type::Fallible(Box::new(Type::Array(Box::new(
                        Type::String,
                    )))));
                }
                if name == "replace" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'replace' expects 3 arguments, found {}", args.len()),
                            "Call it like `replace(text, from, to)`.",
                        ));
                    }
                    for arg in args {
                        let ty = self.check_expr(arg)?;
                        if ty != Type::String {
                            return Err(diag(
                                arg.span,
                                format!("'replace' expects strings, found {}", ty.display_name()),
                                "Call it like `replace(text, from, to)`.",
                            ));
                        }
                    }
                    return Ok(Type::String);
                }
                if name == "parse_int" || name == "parse_float" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(text)`."),
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects a string, found {}", ty.display_name()),
                            format!("Pass a string value to `{name}(...)`."),
                        ));
                    }
                    let ok_ty = if name == "parse_int" {
                        Type::Int
                    } else {
                        Type::Float
                    };
                    return Ok(Type::Fallible(Box::new(ok_ty)));
                }
                if name == "abs" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'abs' expects 1 argument, found {}", args.len()),
                            "Call it like `abs(x)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if matches!(ty, Type::Int | Type::Float) {
                        return Ok(ty);
                    }
                    return Err(diag(
                        args[0].span,
                        format!("'abs' expects int or float, found {}", ty.display_name()),
                        "Pass an int or float to `abs(...)`.",
                    ));
                }
                if name == "min" || name == "max" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 2 arguments, found {}", args.len()),
                            format!("Call it like `{name}(a, b)`."),
                        ));
                    }
                    let a = self.check_expr(&args[0])?;
                    let b = self.check_expr(&args[1])?;
                    if (a == Type::Int && b == Type::Int) || (a == Type::Float && b == Type::Float)
                    {
                        return Ok(a);
                    }
                    return Err(diag(
                        e.span,
                        format!(
                            "'{name}' expects two ints or two floats, found {} and {}",
                            a.display_name(),
                            b.display_name()
                        ),
                        format!("Pass two matching numbers to `{name}(a, b)`."),
                    ));
                }
                if matches!(name.as_str(), "floor" | "ceil" | "round" | "sqrt") {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(x)`."),
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Float {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects float, found {}", ty.display_name()),
                            format!("Pass a float (or use `to_float(...)`) to `{name}(...)`."),
                        ));
                    }
                    return Ok(Type::Float);
                }
                if name == "pow" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'pow' expects 2 arguments, found {}", args.len()),
                            "Call it like `pow(base, exp)`.",
                        ));
                    }
                    for arg in args {
                        let ty = self.check_expr(arg)?;
                        if ty != Type::Float {
                            return Err(diag(
                                arg.span,
                                format!("'pow' expects float, found {}", ty.display_name()),
                                "Pass floats (or use `to_float(...)`) to `pow(base, exp)`.",
                            ));
                        }
                    }
                    return Ok(Type::Float);
                }
                if name == "read_file" || name == "input" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(text)`."),
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects a string, found {}", ty.display_name()),
                            format!("Pass a string to `{name}(...)`."),
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "write_file" || name == "append_file" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 2 arguments, found {}", args.len()),
                            format!("Call it like `{name}(path, content)`."),
                        ));
                    }
                    for arg in args {
                        let ty = self.check_expr(arg)?;
                        if ty != Type::String {
                            return Err(diag(
                                arg.span,
                                format!("'{name}' expects strings, found {}", ty.display_name()),
                                format!("Call it like `{name}(path, content)`."),
                            ));
                        }
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "spawn" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'spawn' expects 1 argument, found {}", args.len()),
                            "Call it like `let t = spawn(worker)`.",
                        ));
                    }
                    match &args[0].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            if !params.is_empty() || ret.is_some() {
                                return Err(diag(
                                    args[0].span,
                                    "inline 'spawn' lambda must take 0 parameters and return void",
                                    "Write `let t = spawn(fun() { ... })`.",
                                ));
                            }
                            let saved_decl = self.cur_fn_declared.clone();
                            let saved_fall = self.cur_fn_fallible;
                            self.cur_fn_declared = None;
                            self.cur_fn_fallible = false;
                            self.push_scope();
                            let mut lctx = FnCtx {
                                declared: None,
                                inferred: None,
                                is_fallible: false,
                            };
                            for st in body {
                                if let Err(err) = self.check_stmt(st, &mut lctx) {
                                    self.pop_scope();
                                    self.cur_fn_declared = saved_decl;
                                    self.cur_fn_fallible = saved_fall;
                                    return Err(err);
                                }
                            }
                            self.pop_scope();
                            self.cur_fn_declared = saved_decl;
                            self.cur_fn_fallible = saved_fall;
                            return Ok(Type::Int);
                        }
                        ExprKind::Var(fn_name) => {
                            let Some(target) = self.funcs.get(fn_name) else {
                                return Err(diag(
                                    args[0].span,
                                    format!("unknown function '{}'", fn_name),
                                    "Define the worker function before calling `spawn`.",
                                ));
                            };
                            if !target.params.is_empty()
                                || target.is_fallible
                                || target.ret.is_some()
                            {
                                return Err(diag(
                                    args[0].span,
                                    format!(
                                        "spawned function '{}' must take 0 parameters and return nothing",
                                        fn_name
                                    ),
                                    "Example: `fun worker() { say(\"hi\") }`.",
                                ));
                            }
                            return Ok(Type::Int);
                        }
                        _ => {
                            return Err(diag(
                                args[0].span,
                                "'spawn' expects a top-level function name or `fun() { ... }`",
                                "Pass `spawn(worker)` or `spawn(fun() { ... })`.",
                            ));
                        }
                    }
                }
                if name == "join" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'join' expects 1 argument, found {}", args.len()),
                            "Call it like `join(t)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'join' expects a thread handle (int), found {}",
                                t.display_name()
                            ),
                            "Pass the handle returned by `spawn(worker)`.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "join_timeout" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'join_timeout' expects 2 arguments, found {}", args.len()),
                            "Call it like `let done = try join_timeout(t, 500)`.",
                        ));
                    }
                    let th = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if th != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'join_timeout' expects a thread handle (int), found {}",
                                th.display_name()
                            ),
                            "Pass the handle returned by `spawn(worker)`.",
                        ));
                    }
                    let ms = self.check_expr_expect(&args[1], Some(&Type::Int))?;
                    if ms != Type::Int {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "'join_timeout' expects timeout in milliseconds (int), found {}",
                                ms.display_name()
                            ),
                            "Pass a non-negative integer like `500`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Bool)));
                }
                if name == "scope" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'scope' expects 1 argument, found {}", args.len()),
                            "Call it like `scope(fun() { let t = spawn(worker) })`.",
                        ));
                    }
                    match &args[0].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            if !params.is_empty() || ret.is_some() {
                                return Err(diag(
                                    args[0].span,
                                    "inline 'scope' lambda must take 0 parameters and return void",
                                    "Write `scope(fun() { ... })`.",
                                ));
                            }
                            let saved_decl = self.cur_fn_declared.clone();
                            let saved_fall = self.cur_fn_fallible;
                            self.cur_fn_declared = None;
                            self.cur_fn_fallible = false;
                            self.push_scope();
                            let mut lctx = FnCtx {
                                declared: None,
                                inferred: None,
                                is_fallible: false,
                            };
                            for st in body {
                                if let Err(err) = self.check_stmt(st, &mut lctx) {
                                    self.pop_scope();
                                    self.cur_fn_declared = saved_decl;
                                    self.cur_fn_fallible = saved_fall;
                                    return Err(err);
                                }
                            }
                            self.pop_scope();
                            self.cur_fn_declared = saved_decl;
                            self.cur_fn_fallible = saved_fall;
                            return Ok(Type::None);
                        }
                        ExprKind::Var(fn_name) => {
                            let Some(target) = self.funcs.get(fn_name) else {
                                return Err(diag(
                                    args[0].span,
                                    format!("unknown function '{}'", fn_name),
                                    "Define the scope function before calling `scope`.",
                                ));
                            };
                            if !target.params.is_empty()
                                || target.is_fallible
                                || target.ret.is_some()
                            {
                                return Err(diag(
                                    args[0].span,
                                    format!(
                                        "scope function '{}' must take 0 parameters and return nothing",
                                        fn_name
                                    ),
                                    "Example: `fun work() { let t = spawn(worker) }`.",
                                ));
                            }
                            return Ok(Type::None);
                        }
                        _ => {
                            return Err(diag(
                                args[0].span,
                                "'scope' expects a top-level function name or `fun() { ... }`",
                                "Pass `scope(work)` or `scope(fun() { ... })`.",
                            ));
                        }
                    }
                }
                if name == "race" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'race' expects 2 arguments, found {}", args.len()),
                            "Call it like `let winner = race(worker_a, worker_b)`.",
                        ));
                    }
                    for arg in args {
                        match &arg.kind {
                            ExprKind::Lambda { params, ret, body } => {
                                if !params.is_empty() || ret.is_some() {
                                    return Err(diag(
                                        arg.span,
                                        "inline 'race' lambda must take 0 parameters and return void",
                                        "Write `race(fun() { ... }, fun() { ... })`.",
                                    ));
                                }
                                let saved_decl = self.cur_fn_declared.clone();
                                let saved_fall = self.cur_fn_fallible;
                                self.cur_fn_declared = None;
                                self.cur_fn_fallible = false;
                                self.push_scope();
                                let mut lctx = FnCtx {
                                    declared: None,
                                    inferred: None,
                                    is_fallible: false,
                                };
                                for st in body {
                                    if let Err(err) = self.check_stmt(st, &mut lctx) {
                                        self.pop_scope();
                                        self.cur_fn_declared = saved_decl;
                                        self.cur_fn_fallible = saved_fall;
                                        return Err(err);
                                    }
                                }
                                self.pop_scope();
                                self.cur_fn_declared = saved_decl;
                                self.cur_fn_fallible = saved_fall;
                            }
                            ExprKind::Var(fn_name) => {
                                let Some(target) = self.funcs.get(fn_name) else {
                                    return Err(diag(
                                        arg.span,
                                        format!("unknown function '{}'", fn_name),
                                        "Define the worker function before calling `race`.",
                                    ));
                                };
                                if !target.params.is_empty()
                                    || target.is_fallible
                                    || target.ret.is_some()
                                {
                                    return Err(diag(
                                        arg.span,
                                        format!(
                                            "raced function '{}' must take 0 parameters and return nothing",
                                            fn_name
                                        ),
                                        "Example: `fun fast() { sleep(5) }`.",
                                    ));
                                }
                            }
                            _ => {
                                return Err(diag(
                                    arg.span,
                                    "'race' expects top-level function names or `fun() { ... }`",
                                    "Pass `race(worker_a, worker_b)` or inline lambdas.",
                                ));
                            }
                        }
                    }
                    return Ok(Type::Int);
                }
                if name == "collect_cycles" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'collect_cycles' expects 0 arguments, found {}", args.len()),
                            "Call it like `collect_cycles()`.",
                        ));
                    }
                    return Ok(Type::Int);
                }
                if name == "gc_stats" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'gc_stats' expects 0 arguments, found {}", args.len()),
                            "Call it like `gc_stats()`.",
                        ));
                    }
                    return Ok(Type::Map(Box::new(Type::String), Box::new(Type::Int)));
                }
                if name == "sha256" || name == "base64_encode" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(text)`."),
                        ));
                    }
                    let t = self.check_expr(&args[0])?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects a string, found {}", t.display_name()),
                            "Pass a string value.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "base64_decode" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'base64_decode' expects 1 argument, found {}", args.len()),
                            "Call it like `try base64_decode(encoded)`.",
                        ));
                    }
                    let t = self.check_expr(&args[0])?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'base64_decode' expects a string, found {}",
                                t.display_name()
                            ),
                            "Pass a Base64 string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "hmac_sha256" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'hmac_sha256' expects 2 arguments, found {}", args.len()),
                            "Call it like `hmac_sha256(key, message)`.",
                        ));
                    }
                    let kt = self.check_expr(&args[0])?;
                    let mt = self.check_expr(&args[1])?;
                    if kt != Type::String || mt != Type::String {
                        return Err(diag(
                            e.span,
                            "'hmac_sha256' expects (string, string)",
                            "Pass both key and message as strings.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "format_time_iso" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'format_time_iso' expects 1 argument, found {}", args.len()),
                            "Call it like `format_time_iso(time_ms())`.",
                        ));
                    }
                    let t = self.check_expr(&args[0])?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'format_time_iso' expects an int, found {}",
                                t.display_name()
                            ),
                            "Pass Unix epoch milliseconds as an int.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "mock_fs" || name == "mock_http" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 2 arguments, found {}", args.len()),
                            if name == "mock_fs" {
                                "Call it like `mock_fs(\"data/a.txt\", \"hello\")`."
                            } else {
                                "Call it like `mock_http(\"http://example.com\", \"ok\")`."
                            },
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t0 != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'{name}' expects string as first argument, found {}",
                                t0.display_name()
                            ),
                            "Pass a string path or URL.",
                        ));
                    }
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t1 != Type::String {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "'{name}' expects string as second argument, found {}",
                                t1.display_name()
                            ),
                            "Pass the mocked string content or response body.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "mock_reset" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'mock_reset' expects 0 arguments, found {}", args.len()),
                            "Call it like `mock_reset()`.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "prop_seed" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'prop_seed' expects 1 argument, found {}", args.len()),
                            "Call it like `prop_seed(42)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!("'prop_seed' expects int, found {}", t.display_name()),
                            "Pass an integer seed like `42`.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "prop_int" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'prop_int' expects 2 arguments, found {}", args.len()),
                            "Call it like `prop_int(0, 100)`.",
                        ));
                    }
                    for a in args {
                        let t = self.check_expr_expect(a, Some(&Type::Int))?;
                        if t != Type::Int {
                            return Err(diag(
                                a.span,
                                format!(
                                    "'prop_int' expects int bounds, found {}",
                                    t.display_name()
                                ),
                                "Pass integer min and max bounds.",
                            ));
                        }
                    }
                    return Ok(Type::Int);
                }
                if name == "prop_float" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'prop_float' expects 2 arguments, found {}", args.len()),
                            "Call it like `prop_float(0.0, 1.0)`.",
                        ));
                    }
                    for a in args {
                        let t = self.check_expr_expect(a, Some(&Type::Float))?;
                        if t != Type::Float {
                            return Err(diag(
                                a.span,
                                format!(
                                    "'prop_float' expects float bounds, found {}",
                                    t.display_name()
                                ),
                                "Pass float min and max bounds.",
                            ));
                        }
                    }
                    return Ok(Type::Float);
                }
                if name == "prop_bool" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'prop_bool' expects 0 arguments, found {}", args.len()),
                            "Call it like `prop_bool()`.",
                        ));
                    }
                    return Ok(Type::Bool);
                }
                if name == "prop_string" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'prop_string' expects 1 argument, found {}", args.len()),
                            "Call it like `prop_string(16)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'prop_string' expects int max_len, found {}",
                                t.display_name()
                            ),
                            "Pass a non-negative integer max length.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "prop_int_array" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'prop_int_array' expects 3 arguments, found {}", args.len()),
                            "Call it like `prop_int_array(8, -10, 10)`.",
                        ));
                    }
                    for a in args {
                        let t = self.check_expr_expect(a, Some(&Type::Int))?;
                        if t != Type::Int {
                            return Err(diag(
                                a.span,
                                format!(
                                    "'prop_int_array' expects int arguments, found {}",
                                    t.display_name()
                                ),
                                "Pass (max_len, min, max) as ints.",
                            ));
                        }
                    }
                    return Ok(Type::Array(Box::new(Type::Int)));
                }
                if name == "prop_check_int" {
                    if args.len() != 5 {
                        return Err(diag(
                            e.span,
                            format!("'prop_check_int' expects 5 arguments, found {}", args.len()),
                            "Call it like `prop_check_int(\"name\", 100, -50, 50, fun(x: int) -> bool { return x == x })`.",
                        ));
                    }
                    let nt = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if nt != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'prop_check_int' expects string name, found {}",
                                nt.display_name()
                            ),
                            "Pass a property name string.",
                        ));
                    }
                    for a in &args[1..4] {
                        let t = self.check_expr_expect(a, Some(&Type::Int))?;
                        if t != Type::Int {
                            return Err(diag(
                                a.span,
                                format!(
                                    "'prop_check_int' expects int for cases/min/max, found {}",
                                    t.display_name()
                                ),
                                "Pass integer cases, min, and max.",
                            ));
                        }
                    }
                    match &args[4].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            if params.len() != 1 {
                                return Err(diag(
                                    args[4].span,
                                    "inline 'prop_check_int' lambda must take 1 int parameter and return bool",
                                    "Write `fun(x: int) -> bool { return ... }`.",
                                ));
                            }
                            let pty = self.resolve_type(&params[0].1, params[0].2)?;
                            if pty != Type::Int {
                                return Err(diag(
                                    params[0].2,
                                    "property predicate parameter must have type 'int'",
                                    "Use `fun(x: int) -> bool { ... }`.",
                                ));
                            }
                            let rty = match ret {
                                Some(rt) => self.resolve_type(rt, args[4].span)?,
                                None => Type::None,
                            };
                            if rty != Type::Bool {
                                return Err(diag(
                                    args[4].span,
                                    "property predicate lambda must declare `-> bool`",
                                    "Write `fun(x: int) -> bool { return ... }`.",
                                ));
                            }
                            let saved_decl = self.cur_fn_declared.clone();
                            let saved_fall = self.cur_fn_fallible;
                            self.cur_fn_declared = Some(Type::Bool);
                            self.cur_fn_fallible = false;
                            self.push_scope();
                            self.declare(
                                params[0].0.clone(),
                                Binding {
                                    ty: Type::Int,
                                    mutable: false,
                                },
                            );
                            let mut lctx = FnCtx {
                                declared: Some(Type::Bool),
                                inferred: None,
                                is_fallible: false,
                            };
                            for st in body {
                                if let Err(err) = self.check_stmt(st, &mut lctx) {
                                    self.pop_scope();
                                    self.cur_fn_declared = saved_decl;
                                    self.cur_fn_fallible = saved_fall;
                                    return Err(err);
                                }
                            }
                            self.pop_scope();
                            self.cur_fn_declared = saved_decl;
                            self.cur_fn_fallible = saved_fall;
                            if !self.block_always_returns(body) {
                                return Err(diag(
                                    args[4].span,
                                    "property predicate lambda must return a bool on all paths",
                                    "Add `return true` or `return false`.",
                                ));
                            }
                        }
                        ExprKind::Var(fn_name) => {
                            let Some(target) = self.funcs.get(fn_name) else {
                                return Err(diag(
                                    args[4].span,
                                    format!("unknown function '{}'", fn_name),
                                    "Define the predicate function before calling `prop_check_int`.",
                                ));
                            };
                            if target.params.len() != 1
                                || target.params[0].1 != TypeName::Int
                                || target.ret != Some(TypeName::Bool)
                                || target.is_fallible
                            {
                                return Err(diag(
                                    args[4].span,
                                    format!(
                                        "property predicate '{}' must have signature `fun(x: int) -> bool`",
                                        fn_name
                                    ),
                                    "Example: `fun is_valid(x: int) -> bool { return x >= 0 }`.",
                                ));
                            }
                        }
                        _ => {
                            return Err(diag(
                                args[4].span,
                                "'prop_check_int' expects a predicate function name or `fun(x: int) -> bool { ... }`",
                                "Pass a predicate function or inline lambda.",
                            ));
                        }
                    }
                    return Ok(Type::Bool);
                }
                if name == "args" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'args' expects 0 arguments, found {}", args.len()),
                            "Call it like `args()`.",
                        ));
                    }
                    return Ok(Type::Array(Box::new(Type::String)));
                }
                if name == "time_ms" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'time_ms' expects 0 arguments, found {}", args.len()),
                            "Call it like `time_ms()`.",
                        ));
                    }
                    return Ok(Type::Int);
                }
                if name == "sleep" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'sleep' expects 1 argument, found {}", args.len()),
                            "Call it like `sleep(50)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'sleep' expects int milliseconds, found {}",
                                t.display_name()
                            ),
                            "Pass an integer number of milliseconds.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "env" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'env' expects 1 argument, found {}", args.len()),
                            "Call it like `env(\"PATH\")`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'env' expects a string name, found {}", t.display_name()),
                            "Pass a string variable name.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "list_dir" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'list_dir' expects 1 argument, found {}", args.len()),
                            "Call it like `list_dir(\".\")`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'list_dir' expects a string path, found {}",
                                t.display_name()
                            ),
                            "Pass a directory path string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Array(Box::new(
                        Type::String,
                    )))));
                }
                if name == "csv_parse" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'csv_parse' expects 1 argument, found {}", args.len()),
                            "Call it like `csv_parse(text)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            "'csv_parse' expects a string",
                            "Pass CSV text as a string.",
                        ));
                    }
                    return Ok(Type::Array(Box::new(Type::Array(Box::new(Type::String)))));
                }
                if name == "regex_match" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'regex_match' expects 2 arguments, found {}", args.len()),
                            "Call it like `regex_match(\"\\\\d+\", \"abc123\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String {
                        return Err(diag(
                            e.span,
                            "'regex_match' expects (string, string)",
                            "Pass a pattern string and input string.",
                        ));
                    }
                    return Ok(Type::Bool);
                }
                if name == "regex_replace" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'regex_replace' expects 3 arguments, found {}", args.len()),
                            "Call it like `regex_replace(\"\\\\d+\", \"a1b2\", \"#\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String || t2 != Type::String {
                        return Err(diag(
                            e.span,
                            "'regex_replace' expects (string, string, string)",
                            "Pass pattern, text, and replacement strings.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "http_serve" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'http_serve' expects 3 arguments, found {}", args.len()),
                            "Call it like `http_serve(\"127.0.0.1:8080\", \"Hello\", 0)`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::Int))?;
                    if t0 != Type::String || t1 != Type::String || t2 != Type::Int {
                        return Err(diag(
                            e.span,
                            "'http_serve' expects (string, string, int)",
                            "Pass address string, response body string, and max_requests int.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "tcp_listen" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_listen' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_listen(\"127.0.0.1:8080\")`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            "'tcp_listen' expects a string address",
                            "Pass e.g. \"127.0.0.1:8080\".",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "tcp_accept" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_accept' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_accept(listener)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            "'tcp_accept' expects an int listener handle",
                            "Pass the handle returned by `tcp_listen`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "tcp_read" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_read' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_read(stream)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            "'tcp_read' expects an int stream handle",
                            "Pass the handle returned by `tcp_accept`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "tcp_write" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_write' expects 2 arguments, found {}", args.len()),
                            "Call it like `tcp_write(stream, \"hi\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t0 != Type::Int || t1 != Type::String {
                        return Err(diag(
                            e.span,
                            "'tcp_write' expects (int, string)",
                            "Pass stream handle and string data.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "tcp_close" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_close' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_close(handle)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            "'tcp_close' expects an int handle",
                            "Pass a listener or stream handle.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "http_last_status" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_last_status' expects 0 arguments, found {}",
                                args.len()
                            ),
                            "Call it like `http_last_status()`.",
                        ));
                    }
                    return Ok(Type::Int);
                }
                if name == "http_request_headers" {
                    if args.len() != 4 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_request_headers' expects 4 arguments, found {}",
                                args.len()
                            ),
                            "Call it like `http_request_headers(\"POST\", url, body, headers)`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::String))?;
                    let expected_map = Type::Map(Box::new(Type::String), Box::new(Type::String));
                    let t3 = self.check_expr_expect(&args[3], Some(&expected_map))?;
                    if t0 != Type::String
                        || t1 != Type::String
                        || t2 != Type::String
                        || t3 != expected_map
                    {
                        return Err(diag(
                            e.span,
                            "'http_request_headers' expects (string, string, string, map[string, string])",
                            "Pass (method, url, body, headers).",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "http_stream_open" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_open' expects 3 arguments, found {}",
                                args.len()
                            ),
                            "Call it like `http_stream_open(\"GET\", \"http://example.com/events\", \"\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String || t2 != Type::String {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_open' expects (string, string, string), found ({}, {}, {})",
                                t0.display_name(),
                                t1.display_name(),
                                t2.display_name()
                            ),
                            "Pass (method, url, body) strings.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "http_stream_next" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_next' expects 1 argument, found {}",
                                args.len()
                            ),
                            "Call it like `http_stream_next(handle)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'http_stream_next' expects an int handle, found {}",
                                t.display_name()
                            ),
                            "Pass the handle returned by `http_stream_open`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "http_stream_close" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_close' expects 1 argument, found {}",
                                args.len()
                            ),
                            "Call it like `http_stream_close(handle)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'http_stream_close' expects an int handle, found {}",
                                t.display_name()
                            ),
                            "Pass the handle returned by `http_stream_open`.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "http_get" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'http_get' expects 1 argument, found {}", args.len()),
                            "Call it like `http_get(\"http://example.com\")`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'http_get' expects a string URL, found {}",
                                t.display_name()
                            ),
                            "Pass an `http://...` URL string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "http_post" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'http_post' expects 2 arguments, found {}", args.len()),
                            "Call it like `http_post(\"http://example.com\", \"body\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_post' expects (string, string), found ({}, {})",
                                t0.display_name(),
                                t1.display_name()
                            ),
                            "Pass a URL string and a body string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "csv_parse" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'csv_parse' expects 1 argument, found {}", args.len()),
                            "Call it like `csv_parse(text)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            "'csv_parse' expects a string",
                            "Pass CSV text as a string.",
                        ));
                    }
                    return Ok(Type::Array(Box::new(Type::Array(Box::new(Type::String)))));
                }
                if name == "regex_match" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'regex_match' expects 2 arguments, found {}", args.len()),
                            "Call it like `regex_match(\"\\\\d+\", \"abc123\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String {
                        return Err(diag(
                            e.span,
                            "'regex_match' expects (string, string)",
                            "Pass a pattern string and input string.",
                        ));
                    }
                    return Ok(Type::Bool);
                }
                if name == "regex_replace" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'regex_replace' expects 3 arguments, found {}", args.len()),
                            "Call it like `regex_replace(\"\\\\d+\", \"a1b2\", \"#\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String || t2 != Type::String {
                        return Err(diag(
                            e.span,
                            "'regex_replace' expects (string, string, string)",
                            "Pass pattern, text, and replacement strings.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "http_serve" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'http_serve' expects 3 arguments, found {}", args.len()),
                            "Call it like `http_serve(\"127.0.0.1:8080\", \"Hello\", 0)`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::Int))?;
                    if t0 != Type::String || t1 != Type::String || t2 != Type::Int {
                        return Err(diag(
                            e.span,
                            "'http_serve' expects (string, string, int)",
                            "Pass address string, response body string, and max_requests int.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "tcp_listen" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_listen' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_listen(\"127.0.0.1:8080\")`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            "'tcp_listen' expects a string address",
                            "Pass e.g. \"127.0.0.1:8080\".",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "tcp_accept" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_accept' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_accept(listener)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            "'tcp_accept' expects an int listener handle",
                            "Pass the handle returned by `tcp_listen`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "tcp_read" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_read' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_read(stream)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            "'tcp_read' expects an int stream handle",
                            "Pass the handle returned by `tcp_accept`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "tcp_write" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_write' expects 2 arguments, found {}", args.len()),
                            "Call it like `tcp_write(stream, \"hi\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t0 != Type::Int || t1 != Type::String {
                        return Err(diag(
                            e.span,
                            "'tcp_write' expects (int, string)",
                            "Pass stream handle and string data.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "tcp_close" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'tcp_close' expects 1 argument, found {}", args.len()),
                            "Call it like `tcp_close(handle)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            "'tcp_close' expects an int handle",
                            "Pass a listener or stream handle.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "http_last_status" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_last_status' expects 0 arguments, found {}",
                                args.len()
                            ),
                            "Call it like `http_last_status()`.",
                        ));
                    }
                    return Ok(Type::Int);
                }
                if name == "http_request_headers" {
                    if args.len() != 4 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_request_headers' expects 4 arguments, found {}",
                                args.len()
                            ),
                            "Call it like `http_request_headers(\"POST\", url, body, headers)`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::String))?;
                    let expected_map = Type::Map(Box::new(Type::String), Box::new(Type::String));
                    let t3 = self.check_expr_expect(&args[3], Some(&expected_map))?;
                    if t0 != Type::String
                        || t1 != Type::String
                        || t2 != Type::String
                        || t3 != expected_map
                    {
                        return Err(diag(
                            e.span,
                            "'http_request_headers' expects (string, string, string, map[string, string])",
                            "Pass (method, url, body, headers).",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "http_stream_open" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_open' expects 3 arguments, found {}",
                                args.len()
                            ),
                            "Call it like `http_stream_open(\"GET\", \"http://example.com/events\", \"\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    let t2 = self.check_expr_expect(&args[2], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String || t2 != Type::String {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_open' expects (string, string, string), found ({}, {}, {})",
                                t0.display_name(),
                                t1.display_name(),
                                t2.display_name()
                            ),
                            "Pass (method, url, body) strings.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "http_stream_next" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_next' expects 1 argument, found {}",
                                args.len()
                            ),
                            "Call it like `http_stream_next(handle)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'http_stream_next' expects an int handle, found {}",
                                t.display_name()
                            ),
                            "Pass the handle returned by `http_stream_open`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "http_stream_close" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_stream_close' expects 1 argument, found {}",
                                args.len()
                            ),
                            "Call it like `http_stream_close(handle)`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::Int))?;
                    if t != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'http_stream_close' expects an int handle, found {}",
                                t.display_name()
                            ),
                            "Pass the handle returned by `http_stream_open`.",
                        ));
                    }
                    return Ok(Type::None);
                }
                if name == "http_get" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'http_get' expects 1 argument, found {}", args.len()),
                            "Call it like `http_get(\"http://example.com\")`.",
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'http_get' expects a string URL, found {}",
                                t.display_name()
                            ),
                            "Pass an `http://...` URL string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "http_post" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'http_post' expects 2 arguments, found {}", args.len()),
                            "Call it like `http_post(\"http://example.com\", \"body\")`.",
                        ));
                    }
                    let t0 = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    let t1 = self.check_expr_expect(&args[1], Some(&Type::String))?;
                    if t0 != Type::String || t1 != Type::String {
                        return Err(diag(
                            e.span,
                            format!(
                                "'http_post' expects (string, string), found ({}, {})",
                                t0.display_name(),
                                t1.display_name()
                            ),
                            "Pass a URL string and a body string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::String)));
                }
                if name == "make_dir" || name == "delete_file" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(\"path\")`."),
                        ));
                    }
                    let t = self.check_expr_expect(&args[0], Some(&Type::String))?;
                    if t != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects a string path, found {}", t.display_name()),
                            "Pass a path string.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "json_object" || name == "json_array" {
                    if !args.is_empty() {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 0 arguments, found {}", args.len()),
                            format!("Call it like `{name}()`."),
                        ));
                    }
                    return Ok(Type::Json);
                }
                if name == "json_from_str" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'json_from_str' expects 1 argument, found {}", args.len()),
                            "Call it like `json_from_str(s)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'json_from_str' expects string, found {}",
                                ty.display_name()
                            ),
                            "Pass a string to `json_from_str(...)`.",
                        ));
                    }
                    return Ok(Type::Json);
                }
                if name == "json_from_int" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'json_from_int' expects 1 argument, found {}", args.len()),
                            "Call it like `json_from_int(n)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!("'json_from_int' expects int, found {}", ty.display_name()),
                            "Pass an int to `json_from_int(...)`.",
                        ));
                    }
                    return Ok(Type::Json);
                }
                if name == "json_from_float" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'json_from_float' expects 1 argument, found {}", args.len()),
                            "Call it like `json_from_float(x)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Float {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'json_from_float' expects float, found {}",
                                ty.display_name()
                            ),
                            "Pass a float to `json_from_float(...)`.",
                        ));
                    }
                    return Ok(Type::Json);
                }
                if name == "json_from_bool" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'json_from_bool' expects 1 argument, found {}", args.len()),
                            "Call it like `json_from_bool(b)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Bool {
                        return Err(diag(
                            args[0].span,
                            format!("'json_from_bool' expects bool, found {}", ty.display_name()),
                            "Pass a bool to `json_from_bool(...)`.",
                        ));
                    }
                    return Ok(Type::Json);
                }
                if name == "json_parse" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'json_parse' expects 1 argument, found {}", args.len()),
                            "Call it like `json_parse(text)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!("'json_parse' expects string, found {}", ty.display_name()),
                            "Pass a JSON string to `json_parse(...)`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Json)));
                }
                if name == "json_stringify" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'json_stringify' expects 1 argument, found {}", args.len()),
                            "Call it like `json_stringify(val)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Json {
                        return Err(diag(
                            args[0].span,
                            format!("'json_stringify' expects json, found {}", ty.display_name()),
                            "Pass a json value to `json_stringify(...)`.",
                        ));
                    }
                    return Ok(Type::String);
                }
                if name == "json_get" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'json_get' expects 2 arguments, found {}", args.len()),
                            "Call it like `json_get(obj, key)`.",
                        ));
                    }
                    let obj = self.check_expr(&args[0])?;
                    let key = self.check_expr(&args[1])?;
                    if obj != Type::Json {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'json_get' expects json object, found {}",
                                obj.display_name()
                            ),
                            "Call it like `json_get(obj, key)`.",
                        ));
                    }
                    if key != Type::String {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "'json_get' key must be string, found {}",
                                key.display_name()
                            ),
                            "Pass a string key to `json_get(obj, key)`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Json)));
                }
                if name == "json_at" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'json_at' expects 2 arguments, found {}", args.len()),
                            "Call it like `json_at(arr, index)`.",
                        ));
                    }
                    let arr = self.check_expr(&args[0])?;
                    let idx = self.check_expr(&args[1])?;
                    if arr != Type::Json {
                        return Err(diag(
                            args[0].span,
                            format!("'json_at' expects json array, found {}", arr.display_name()),
                            "Call it like `json_at(arr, index)`.",
                        ));
                    }
                    if idx != Type::Int {
                        return Err(diag(
                            args[1].span,
                            format!("'json_at' index must be int, found {}", idx.display_name()),
                            "Pass an integer index to `json_at(arr, index)`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Json)));
                }
                if matches!(
                    name.as_str(),
                    "json_as_string" | "json_as_int" | "json_as_float" | "json_as_bool"
                ) {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'{name}' expects 1 argument, found {}", args.len()),
                            format!("Call it like `{name}(val)`."),
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Json {
                        return Err(diag(
                            args[0].span,
                            format!("'{name}' expects json, found {}", ty.display_name()),
                            format!("Pass a json value to `{name}(...)`."),
                        ));
                    }
                    let ok_ty = match name.as_str() {
                        "json_as_string" => Type::String,
                        "json_as_int" => Type::Int,
                        "json_as_float" => Type::Float,
                        _ => Type::Bool,
                    };
                    return Ok(Type::Fallible(Box::new(ok_ty)));
                }
                if name == "json_set" {
                    if args.len() != 3 {
                        return Err(diag(
                            e.span,
                            format!("'json_set' expects 3 arguments, found {}", args.len()),
                            "Call it like `json_set(obj, key, val)`.",
                        ));
                    }
                    let obj = self.check_expr(&args[0])?;
                    let key = self.check_expr(&args[1])?;
                    let val = self.check_expr(&args[2])?;
                    if obj != Type::Json || key != Type::String || val != Type::Json {
                        return Err(diag(
                            e.span,
                            "'json_set' expects (json, string, json)",
                            "Call it like `json_set(obj, key, val)`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "json_push" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'json_push' expects 2 arguments, found {}", args.len()),
                            "Call it like `json_push(arr, val)`.",
                        ));
                    }
                    let arr = self.check_expr(&args[0])?;
                    let val = self.check_expr(&args[1])?;
                    if arr != Type::Json || val != Type::Json {
                        return Err(diag(
                            e.span,
                            "'json_push' expects (json, json)",
                            "Call it like `json_push(arr, val)`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::None)));
                }
                if name == "file_exists" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'file_exists' expects 1 argument, found {}", args.len()),
                            "Call it like `file_exists(path)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::String {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "'file_exists' expects a string, found {}",
                                ty.display_name()
                            ),
                            "Pass a path string to `file_exists(...)`.",
                        ));
                    }
                    return Ok(Type::Bool);
                }
                if name == "to_float" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'to_float' expects 1 argument, found {}", args.len()),
                            "Call it like `to_float(n)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Int {
                        return Err(diag(
                            args[0].span,
                            format!("'to_float' expects int, found {}", ty.display_name()),
                            "Pass an int to `to_float(...)`.",
                        ));
                    }
                    return Ok(Type::Float);
                }
                if name == "to_int" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'to_int' expects 1 argument, found {}", args.len()),
                            "Call it like `to_int(x)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if ty != Type::Float {
                        return Err(diag(
                            args[0].span,
                            format!("'to_int' expects float, found {}", ty.display_name()),
                            "Pass a float to `to_int(...)`.",
                        ));
                    }
                    return Ok(Type::Fallible(Box::new(Type::Int)));
                }
                if name == "str" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'str' expects 1 argument, found {}", args.len()),
                            "Call it like `str(value)`.",
                        ));
                    }
                    let ty = self.check_expr(&args[0])?;
                    if matches!(ty, Type::Int | Type::Float | Type::Bool | Type::String) {
                        return Ok(Type::String);
                    }
                    return Err(diag(
                        args[0].span,
                        format!(
                            "'str' expects an int, float, bool, or string, found {}",
                            ty.display_name()
                        ),
                        "Pass an int, float, bool, or string to `str(...)`.",
                    ));
                }
                if name == "pop" {
                    if args.len() != 1 {
                        return Err(diag(
                            e.span,
                            format!("'pop' expects 1 argument, found {}", args.len()),
                            "Call it like `pop(items)`.",
                        ));
                    }
                    let arr_ty = self.check_expr(&args[0])?;
                    let Type::Array(elem_ty) = arr_ty else {
                        return Err(diag(
                            args[0].span,
                            format!("'pop' expects an array, found {}", arr_ty.display_name()),
                            "Pass an array value to `pop(...)`.",
                        ));
                    };
                    return Ok(*elem_ty);
                }
                if name == "remove_at" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'remove_at' expects 2 arguments, found {}", args.len()),
                            "Call it like `remove_at(items, index)`.",
                        ));
                    }
                    let arr_ty = self.check_expr(&args[0])?;
                    let Type::Array(elem_ty) = arr_ty else {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "first argument to 'remove_at' must be an array, found {}",
                                arr_ty.display_name()
                            ),
                            "Call it like `remove_at(items, index)`.",
                        ));
                    };
                    let idx_ty = self.check_expr(&args[1])?;
                    if idx_ty != Type::Int {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "second argument to 'remove_at' must be int, found {}",
                                idx_ty.display_name()
                            ),
                            "Pass an integer index to `remove_at(items, index)`.",
                        ));
                    }
                    return Ok(*elem_ty);
                }
                if name == "push" {
                    if args.len() != 2 {
                        return Err(diag(
                            e.span,
                            format!("'push' expects 2 arguments, found {}", args.len()),
                            "Call it like `push(items, value)`.",
                        ));
                    }
                    let arr_ty = self.check_expr(&args[0])?;
                    let Type::Array(elem_ty) = arr_ty else {
                        return Err(diag(
                            args[0].span,
                            format!(
                                "first argument to 'push' must be an array, found {}",
                                arr_ty.display_name()
                            ),
                            "Call it like `push(items, value)`.",
                        ));
                    };
                    let val_ty = self.check_expr_expect(&args[1], Some(&elem_ty))?;
                    if val_ty != *elem_ty {
                        return Err(diag(
                            args[1].span,
                            format!(
                                "cannot push {} into array of {}",
                                val_ty.display_name(),
                                elem_ty.display_name()
                            ),
                            "Push a value that matches the array's element type.",
                        ));
                    }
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
                    let pt = self.resolve_type(&f.params[i].1, f.params[i].2)?;
                    let at = self.check_expr_expect(arg, Some(&pt))?;
                    if at != pt {
                        return Err(diag(
                            arg.span,
                            format!(
                                "argument {} to '{}' has type {}, expected {}",
                                i + 1,
                                name,
                                at.display_name(),
                                pt.display_name()
                            ),
                            "Pass a value of the expected type.",
                        ));
                    }
                }
                let base = match f.ret.as_ref() {
                    Some(t) => self.resolve_type(t, f.name_span)?,
                    None => Type::None,
                };
                if f.is_fallible {
                    Ok(Type::Fallible(Box::new(base)))
                } else {
                    Ok(base)
                }
            }
            ExprKind::Try { expr } => {
                // Note: check_stmt tracks ctx.is_fallible? We'll verify via self.cur_fn_fallible!
                let inner = self.check_expr(expr)?;
                let Type::Fallible(ok_ty) = inner else {
                    return Err(diag(
                        e.span,
                        format!(
                            "'try' expects a fallible value, found {}",
                            inner.display_name()
                        ),
                        "Use `try` only on calls to functions whose return type ends with `!`.",
                    ));
                };
                if !self.cur_fn_fallible {
                    return Err(diag(
                        e.span,
                        "cannot use 'try' inside a non-fallible function",
                        "Mark this function's return type with `!`, or handle the error with `or` / `catch`.",
                    ));
                }
                Ok(*ok_ty)
            }
            ExprKind::Or { expr, fallback } => {
                let inner = self.check_expr(expr)?;
                let Type::Fallible(ok_ty) = inner else {
                    return Err(diag(
                        e.span,
                        format!(
                            "'or' expects a fallible value, found {}",
                            inner.display_name()
                        ),
                        "Use `or` only on calls to functions returning `T !`.",
                    ));
                };
                if *ok_ty == Type::None {
                    return Err(diag(
                        e.span,
                        "cannot use 'or' with a void-or-error call ('!')",
                        "Handle it with `try` or `catch err { ... }` instead.",
                    ));
                }
                let fb_ty = self.check_expr_expect(fallback, Some(&ok_ty))?;
                if fb_ty != *ok_ty {
                    return Err(diag(
                        fallback.span,
                        format!(
                            "'or' fallback has type {}, expected {}",
                            fb_ty.display_name(),
                            ok_ty.display_name()
                        ),
                        "Make the fallback value match the success type of the call.",
                    ));
                }
                Ok(*ok_ty)
            }
            ExprKind::Catch {
                expr,
                err_name,
                body,
                ..
            } => {
                let inner = self.check_expr(expr)?;
                let Type::Fallible(ok_ty) = inner else {
                    return Err(diag(
                        e.span,
                        format!(
                            "'catch' expects a fallible value, found {}",
                            inner.display_name()
                        ),
                        "Use `catch` only on calls to functions returning `T !` or `!`.",
                    ));
                };
                self.push_scope();
                self.declare(
                    err_name.clone(),
                    Binding {
                        ty: Type::String,
                        mutable: false,
                    },
                );
                let mut catch_ctx = FnCtx {
                    declared: self.cur_fn_declared.clone(),
                    inferred: None,
                    is_fallible: self.cur_fn_fallible,
                };
                for st in body {
                    if let Err(err) = self.check_stmt(st, &mut catch_ctx) {
                        self.pop_scope();
                        return Err(err);
                    }
                }
                self.pop_scope();
                if *ok_ty != Type::None && !self.block_always_exits(body) {
                    return Err(diag(
                        e.span,
                        "'catch' block must exit with return, fail, break, or continue",
                        "End the `catch` block with `return`, `fail`, `break`, or `continue`, or use `or <fallback>` for a default value.",
                    ));
                }
                Ok(*ok_ty)
            }
            ExprKind::Lambda { .. } => Err(diag(
                e.span,
                "inline functions can currently only be passed to 'map' or 'filter'",
                "Example: `map(xs, fun(x: int) -> int { return x * 2 })`.",
            )),
        }
    }
}

mod generics;
mod restrictions;
pub use generics::monomorphize;

pub fn check(program: &Program) -> Result<(), Diagnostic> {
    let mono = monomorphize(program)?;
    let mut c = Checker::new(&mono);
    c.check_program()?;
    restrictions::check_no_extern_in_restricted(&mono)
}
