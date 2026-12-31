use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use parser::{Expr, ExprKind, Function, Program, Stmt, StmtKind, StructDef, TypeName};

use crate::Diag;

const BUILTINS: &[&str] = &[
    "say",
    "len",
    "push",
    "has",
    "remove",
    "keys",
    "collect_cycles",
    "gc_stats",
    "sha256",
    "hmac_sha256",
    "base64_encode",
    "base64_decode",
    "format_time_iso",
    "args",
    "env",
    "time_ms",
    "sleep",
    "list_dir",
    "make_dir",
    "delete_file",
    "http_get",
    "http_post",
    "http_stream_open",
    "http_stream_next",
    "http_stream_close",
    "http_last_status",
    "http_request_headers",
    "spawn",
    "join",
    "join_timeout",
    "scope",
    "race",
    "mock_fs",
    "mock_http",
    "mock_reset",
    "prop_seed",
    "prop_int",
    "prop_float",
    "prop_bool",
    "prop_string",
    "prop_int_array",
    "prop_check_int",
];

struct LoadedMod {
    id: usize,
    struct_names: HashSet<String>,
    enum_names: HashSet<String>,
    func_names: HashSet<String>,
    pub_structs: HashSet<String>,
    pub_enums: HashSet<String>,
    pub_funcs: HashSet<String>,
    uses_pub: bool,
    structs: Vec<StructDef>,
    enums: Vec<parser::EnumDef>,
    extern_funs: Vec<parser::ExternFun>,
    functions: Vec<Function>,
}

struct Loader {
    /// Canonical path -> assigned module id (caches diamond imports).
    by_path: HashMap<PathBuf, usize>,
    /// DFS stack of (canonical_path, display_name) for cycle reporting.
    stack: Vec<(PathBuf, String)>,
    mods: Vec<LoadedMod>,
    next_id: usize,
}

impl Loader {
    fn new() -> Self {
        Self {
            by_path: HashMap::new(),
            stack: Vec::new(),
            mods: Vec::new(),
            next_id: 0,
        }
    }

    fn load_entry(&mut self, entry_path: &str, entry_source: &str) -> Result<Program, Diag> {
        let entry_p = Path::new(entry_path);
        let entry_canon = fs::canonicalize(entry_p).unwrap_or_else(|_| entry_p.to_path_buf());
        let entry_display = entry_p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(entry_path)
            .to_string();

        let tokens = lexer::lex(entry_source).map_err(|d| Diag {
            file: entry_path.to_string(),
            line: d.line,
            col: d.col,
            message: d.message,
            help: d.help,
        })?;
        let mut ast = parser::parse(&tokens).map_err(|d| Diag {
            file: entry_path.to_string(),
            line: d.line,
            col: d.col,
            message: d.message,
            help: d.help,
        })?;

        // Fast path: no imports at all.
        if ast.imports.is_empty() {
            return Ok(ast);
        }

        self.stack.push((entry_canon, entry_display));
        let alias_map = self.load_imports(entry_p, &ast)?;
        self.stack.pop();

        // Entry file keeps its own top-level struct/enum/fun names; only alias references are rewritten.
        let empty_set = HashSet::new();
        self.rewrite_program_refs(
            entry_path, &mut ast, None, &empty_set, &empty_set, &empty_set, &alias_map,
        )?;

        let mut merged_structs = Vec::new();
        let mut merged_enums = Vec::new();
        let mut merged_externs: Vec<parser::ExternFun> = Vec::new();
        let mut seen_externs: HashSet<String> = HashSet::new();
        let mut merged_funcs = Vec::new();
        for m in &self.mods {
            merged_structs.extend(m.structs.clone());
            merged_enums.extend(m.enums.clone());
            for ef in &m.extern_funs {
                if seen_externs.insert(ef.name.clone()) {
                    merged_externs.push(ef.clone());
                }
            }
            merged_funcs.extend(m.functions.clone());
        }
        merged_structs.extend(ast.structs);
        merged_enums.extend(ast.enums);
        for ef in ast.extern_funs {
            if seen_externs.insert(ef.name.clone()) {
                merged_externs.push(ef);
            }
        }
        merged_funcs.extend(ast.functions);

        Ok(Program {
            imports: Vec::new(),
            structs: merged_structs,
            enums: merged_enums,
            interfaces: ast.interfaces,
            impl_checks: ast.impl_checks,
            extern_funs: merged_externs,
            functions: merged_funcs,
        })
    }

    fn load_imports(
        &mut self,
        importing_file: &Path,
        ast: &Program,
    ) -> Result<HashMap<String, usize>, Diag> {
        let base_dir = importing_file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let importing_str = importing_file.to_string_lossy().to_string();

        let mut alias_map: HashMap<String, usize> = HashMap::new();
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();

        for imp in &ast.imports {
            if alias_map.contains_key(&imp.alias) {
                return Err(Diag {
                    file: importing_str.clone(),
                    line: imp.alias_span.line,
                    col: imp.alias_span.col,
                    message: format!("duplicate import alias '{}'", imp.alias),
                    help: "Use `as <other_name>` to give each import a unique alias.".to_string(),
                });
            }

            let mut candidate = base_dir.join(&imp.path);
            if !candidate.exists() {
                if let Some(dep) = crate::manifest::resolve_dependency_entry(&imp.path, base_dir) {
                    candidate = dep;
                }
            }
            let canon = fs::canonicalize(&candidate).map_err(|_| Diag {
                file: importing_str.clone(),
                line: imp.path_span.line,
                col: imp.path_span.col,
                message: format!("could not find imported file '{}'", imp.path),
                help: format!("Check the path relative to '{}'.", base_dir.display()),
            })?;

            if !seen_paths.insert(canon.clone()) {
                return Err(Diag {
                    file: importing_str.clone(),
                    line: imp.path_span.line,
                    col: imp.path_span.col,
                    message: format!(
                        "module '{}' is imported more than once in this file",
                        imp.path
                    ),
                    help: "Remove the duplicate `import` line.".to_string(),
                });
            }

            // Circular import check.
            if let Some(pos) = self.stack.iter().position(|(p, _)| p == &canon) {
                let mut chain: Vec<String> =
                    self.stack[pos..].iter().map(|(_, n)| n.clone()).collect();
                chain.push(
                    candidate
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&imp.path)
                        .to_string(),
                );
                return Err(Diag {
                    file: importing_str.clone(),
                    line: imp.path_span.line,
                    col: imp.path_span.col,
                    message: format!("circular import detected: {}", chain.join(" -> ")),
                    help: "Break the import cycle by moving shared types/functions into a separate file.".to_string(),
                });
            }

            // Diamond import cache hit.
            if let Some(&existing_id) = self.by_path.get(&canon) {
                alias_map.insert(imp.alias.clone(), existing_id);
                continue;
            }

            let mod_id = self.load_module(&candidate, &canon, &importing_str, imp.path_span)?;
            alias_map.insert(imp.alias.clone(), mod_id);
        }

        Ok(alias_map)
    }

    fn load_module(
        &mut self,
        file_path: &Path,
        canon: &Path,
        importing_str: &str,
        imp_span: parser::Span,
    ) -> Result<usize, Diag> {
        let display_file = file_path.to_string_lossy().to_string();
        let short_name = file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&display_file)
            .to_string();

        let source = fs::read_to_string(file_path).map_err(|e| Diag {
            file: importing_str.to_string(),
            line: imp_span.line,
            col: imp_span.col,
            message: format!("could not read imported file '{}': {e}", display_file),
            help: "Check that the file exists and is readable.".to_string(),
        })?;
        let tokens = lexer::lex(&source).map_err(|d| Diag {
            file: display_file.clone(),
            line: d.line,
            col: d.col,
            message: d.message,
            help: d.help,
        })?;
        let mut ast = parser::parse(&tokens).map_err(|d| Diag {
            file: display_file.clone(),
            line: d.line,
            col: d.col,
            message: d.message,
            help: d.help,
        })?;

        self.stack.push((canon.to_path_buf(), short_name));
        let sub_aliases = self.load_imports(file_path, &ast)?;
        self.stack.pop();

        let mod_id = self.next_id;
        self.next_id += 1;

        let local_structs: HashSet<String> = ast.structs.iter().map(|s| s.name.clone()).collect();
        let local_enums: HashSet<String> = ast.enums.iter().map(|e| e.name.clone()).collect();
        let local_funcs: HashSet<String> = ast
            .functions
            .iter()
            .filter(|f| f.name != "main")
            .map(|f| f.name.clone())
            .collect();
        let pub_structs: HashSet<String> = ast
            .structs
            .iter()
            .filter(|s| s.is_pub)
            .map(|s| s.name.clone())
            .collect();
        let pub_enums: HashSet<String> = ast
            .enums
            .iter()
            .filter(|e| e.is_pub)
            .map(|e| e.name.clone())
            .collect();
        let pub_funcs: HashSet<String> = ast
            .functions
            .iter()
            .filter(|f| f.name != "main" && f.is_pub)
            .map(|f| f.name.clone())
            .collect();
        let uses_pub = !pub_structs.is_empty() || !pub_enums.is_empty() || !pub_funcs.is_empty();

        // Drop `main()` from imported modules so only entry file's `main()` runs.
        ast.functions.retain(|f| f.name != "main");

        // Mangle definitions.
        for sd in &mut ast.structs {
            sd.name = mangle(mod_id, &sd.name);
        }
        for ed in &mut ast.enums {
            ed.name = mangle(mod_id, &ed.name);
        }
        for f in &mut ast.functions {
            f.name = mangle(mod_id, &f.name);
        }

        // Rewrite references inside this module.
        self.rewrite_program_refs(
            &display_file,
            &mut ast,
            Some(mod_id),
            &local_structs,
            &local_enums,
            &local_funcs,
            &sub_aliases,
        )?;

        self.mods.push(LoadedMod {
            id: mod_id,
            struct_names: local_structs,
            enum_names: local_enums,
            func_names: local_funcs,
            pub_structs,
            pub_enums,
            pub_funcs,
            uses_pub,
            structs: ast.structs,
            enums: ast.enums,
            extern_funs: ast.extern_funs,
            functions: ast.functions,
        });
        self.by_path.insert(canon.to_path_buf(), mod_id);
        Ok(mod_id)
    }

    fn find_mod(&self, id: usize) -> Option<&LoadedMod> {
        self.mods.iter().find(|m| m.id == id)
    }

    fn resolve_alias_type(
        &self,
        file: &str,
        span: parser::Span,
        alias: &str,
        member: &str,
        aliases: &HashMap<String, usize>,
    ) -> Result<String, Diag> {
        let Some(&target_id) = aliases.get(alias) else {
            return Err(Diag {
                file: file.to_string(),
                line: span.line,
                col: span.col,
                message: format!("unknown module '{}'", alias),
                help: format!("Import it first with `import \"{}.krl\"`.", alias),
            });
        };
        let Some(tmod) = self.find_mod(target_id) else {
            return Err(Diag {
                file: file.to_string(),
                line: span.line,
                col: span.col,
                message: format!("internal error: missing module '{}'", alias),
                help: "Please report this compiler bug.".to_string(),
            });
        };
        let is_struct = tmod.struct_names.contains(member);
        let is_enum = tmod.enum_names.contains(member);
        if !is_struct && !is_enum {
            return Err(Diag {
                file: file.to_string(),
                line: span.line,
                col: span.col,
                message: format!("module '{}' has no type '{}'", alias, member),
                help: "Check the struct or enum name in the imported file.".to_string(),
            });
        }
        if tmod.uses_pub {
            let is_pub = (is_struct && tmod.pub_structs.contains(member))
                || (is_enum && tmod.pub_enums.contains(member));
            if !is_pub {
                let kind = if is_enum { "enum" } else { "struct" };
                return Err(Diag {
                    file: file.to_string(),
                    line: span.line,
                    col: span.col,
                    message: format!("{kind} '{}' in module '{}' is private", member, alias),
                    help: format!("Mark it with `pub {kind} {}` to export it.", member),
                });
            }
        }
        Ok(mangle(target_id, member))
    }

    fn rewrite_mangled_args(
        &self,
        args: &str,
        self_mod: Option<usize>,
        local_structs: &HashSet<String>,
        local_enums: &HashSet<String>,
        aliases: &HashMap<String, usize>,
    ) -> String {
        let mut out = args.to_string();
        // Rewrite alias_Member tokens (from mangle_type_name_arg(TypeName::Qualified(alias, member))).
        for (alias, &tid) in aliases {
            if let Some(tmod) = self.find_mod(tid) {
                let mut members: Vec<&String> = tmod
                    .struct_names
                    .iter()
                    .chain(tmod.enum_names.iter())
                    .collect();
                members.sort_by_key(|a| std::cmp::Reverse(a.len()));
                for member in members {
                    let needle = format!("{alias}_{member}");
                    let replacement = mangle(tid, member);
                    out = replace_type_token(&out, &needle, &replacement);
                }
            }
        }
        // Rewrite local struct/enum tokens inside the current module.
        if let Some(mid) = self_mod {
            let mut locals: Vec<&String> = local_structs.iter().chain(local_enums.iter()).collect();
            locals.sort_by_key(|a| std::cmp::Reverse(a.len()));
            for name in locals {
                let replacement = mangle(mid, name);
                out = replace_type_token(&out, name, &replacement);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite_mangled_type_ref(
        &self,
        file: &str,
        span: parser::Span,
        name: &mut String,
        self_mod: Option<usize>,
        local_structs: &HashSet<String>,
        local_enums: &HashSet<String>,
        aliases: &HashMap<String, usize>,
    ) -> Result<(), Diag> {
        let (head, args_opt) = match name.split_once("__") {
            Some((h, a)) => (h.to_string(), Some(a.to_string())),
            None => (name.clone(), None),
        };
        let new_head = if let Some((alias, member)) = head.split_once('.') {
            self.resolve_alias_type(file, span, alias, member, aliases)?
        } else if let Some(mid) = self_mod {
            if local_structs.contains(head.as_str()) || local_enums.contains(head.as_str()) {
                mangle(mid, &head)
            } else {
                head
            }
        } else {
            head
        };
        if let Some(args) = args_opt {
            let new_args =
                self.rewrite_mangled_args(&args, self_mod, local_structs, local_enums, aliases);
            *name = format!("{new_head}__{new_args}");
        } else {
            *name = new_head;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite_type(
        &self,
        file: &str,
        span: parser::Span,
        ty: &mut TypeName,
        self_mod: Option<usize>,
        local_structs: &HashSet<String>,
        local_enums: &HashSet<String>,
        aliases: &HashMap<String, usize>,
    ) -> Result<(), Diag> {
        match ty {
            TypeName::Named(name) => {
                if let Some(mid) = self_mod {
                    if local_structs.contains(name.as_str()) || local_enums.contains(name.as_str())
                    {
                        *name = mangle(mid, name);
                    }
                }
                Ok(())
            }
            TypeName::Qualified(alias, member) => {
                let mangled = self.resolve_alias_type(file, span, alias, member, aliases)?;
                *ty = TypeName::Named(mangled);
                Ok(())
            }
            TypeName::Array(inner) => self.rewrite_type(
                file,
                span,
                inner,
                self_mod,
                local_structs,
                local_enums,
                aliases,
            ),
            TypeName::Map(k, v) => {
                self.rewrite_type(file, span, k, self_mod, local_structs, local_enums, aliases)?;
                self.rewrite_type(file, span, v, self_mod, local_structs, local_enums, aliases)
            }
            TypeName::Generic(name, args) => {
                for a in args {
                    self.rewrite_type(
                        file,
                        span,
                        a,
                        self_mod,
                        local_structs,
                        local_enums,
                        aliases,
                    )?;
                }
                if let Some((alias, member)) = name.split_once('.') {
                    *name = self.resolve_alias_type(file, span, alias, member, aliases)?;
                } else if let Some(mid) = self_mod {
                    if local_structs.contains(name.as_str()) || local_enums.contains(name.as_str())
                    {
                        *name = mangle(mid, name);
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite_program_refs(
        &self,
        file: &str,
        ast: &mut Program,
        self_mod: Option<usize>,
        local_structs: &HashSet<String>,
        local_enums: &HashSet<String>,
        local_funcs: &HashSet<String>,
        aliases: &HashMap<String, usize>,
    ) -> Result<(), Diag> {
        for sd in &mut ast.structs {
            for field in &mut sd.fields {
                self.rewrite_type(
                    file,
                    field.span,
                    &mut field.ty,
                    self_mod,
                    local_structs,
                    local_enums,
                    aliases,
                )?;
            }
        }
        for ed in &mut ast.enums {
            for v in &mut ed.variants {
                if let Some(payload) = &mut v.payload {
                    self.rewrite_type(
                        file,
                        v.span,
                        payload,
                        self_mod,
                        local_structs,
                        local_enums,
                        aliases,
                    )?;
                }
            }
        }
        for f in &mut ast.functions {
            for (_, ty, sp) in &mut f.params {
                self.rewrite_type(file, *sp, ty, self_mod, local_structs, local_enums, aliases)?;
            }
            if let Some(rt) = &mut f.ret {
                self.rewrite_type(
                    file,
                    f.name_span,
                    rt,
                    self_mod,
                    local_structs,
                    local_enums,
                    aliases,
                )?;
            }
            for stmt in &mut f.body {
                self.rewrite_stmt(
                    file,
                    stmt,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite_stmt(
        &self,
        file: &str,
        s: &mut Stmt,
        self_mod: Option<usize>,
        local_structs: &HashSet<String>,
        local_enums: &HashSet<String>,
        local_funcs: &HashSet<String>,
        aliases: &HashMap<String, usize>,
    ) -> Result<(), Diag> {
        match &mut s.kind {
            StmtKind::Let { ty, expr, .. } | StmtKind::VarDecl { ty, expr, .. } => {
                if let Some(t) = ty {
                    self.rewrite_type(
                        file,
                        s.span,
                        t,
                        self_mod,
                        local_structs,
                        local_enums,
                        aliases,
                    )?;
                }
                self.rewrite_expr(
                    file,
                    expr,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )
            }
            StmtKind::Assign { expr, .. }
            | StmtKind::ExprStmt { expr }
            | StmtKind::Fail { expr } => self.rewrite_expr(
                file,
                expr,
                self_mod,
                local_structs,
                local_enums,
                local_funcs,
                aliases,
            ),
            StmtKind::AssignPath { target, expr } => {
                self.rewrite_expr(
                    file,
                    target,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                self.rewrite_expr(
                    file,
                    expr,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )
            }
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                self.rewrite_expr(
                    file,
                    cond,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                for st in then {
                    self.rewrite_stmt(
                        file,
                        st,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                if let Some(eb) = else_branch {
                    for st in eb {
                        self.rewrite_stmt(
                            file,
                            st,
                            self_mod,
                            local_structs,
                            local_enums,
                            local_funcs,
                            aliases,
                        )?;
                    }
                }
                Ok(())
            }
            StmtKind::While { cond, body } => {
                self.rewrite_expr(
                    file,
                    cond,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                for st in body {
                    self.rewrite_stmt(
                        file,
                        st,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            StmtKind::ForIn { iterable, body, .. } => {
                self.rewrite_expr(
                    file,
                    iterable,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                for st in body {
                    self.rewrite_stmt(
                        file,
                        st,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            StmtKind::Return { expr } => {
                if let Some(e) = expr {
                    self.rewrite_expr(
                        file,
                        e,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            StmtKind::Match { expr, arms } => {
                self.rewrite_expr(
                    file,
                    expr,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                for arm in arms {
                    if let parser::MatchPattern::EnumVariant { enum_name, .. } = &mut arm.pattern {
                        self.rewrite_mangled_type_ref(
                            file,
                            arm.span,
                            enum_name,
                            self_mod,
                            local_structs,
                            local_enums,
                            aliases,
                        )?;
                    }
                    for st in &mut arm.body {
                        self.rewrite_stmt(
                            file,
                            st,
                            self_mod,
                            local_structs,
                            local_enums,
                            local_funcs,
                            aliases,
                        )?;
                    }
                }
                Ok(())
            }
            StmtKind::Break | StmtKind::Continue => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rewrite_expr(
        &self,
        file: &str,
        e: &mut Expr,
        self_mod: Option<usize>,
        local_structs: &HashSet<String>,
        local_enums: &HashSet<String>,
        local_funcs: &HashSet<String>,
        aliases: &HashMap<String, usize>,
    ) -> Result<(), Diag> {
        let e_span = e.span;
        match &mut e.kind {
            ExprKind::StructLit { name, fields } => {
                self.rewrite_mangled_type_ref(
                    file,
                    e_span,
                    name,
                    self_mod,
                    local_structs,
                    local_enums,
                    aliases,
                )?;
                for (_, fe, _) in fields {
                    self.rewrite_expr(
                        file,
                        fe,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            ExprKind::Call { callee, args } => {
                for a in args {
                    self.rewrite_expr(
                        file,
                        a,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                let sp = callee.span;
                match &mut callee.kind {
                    ExprKind::Field { object, name } => {
                        if let ExprKind::Var(alias) = &object.kind {
                            if let Some(&target_id) = aliases.get(alias.as_str()) {
                                let Some(tmod) = self.find_mod(target_id) else {
                                    return Err(Diag {
                                        file: file.to_string(),
                                        line: sp.line,
                                        col: sp.col,
                                        message: format!(
                                            "internal error: missing module '{}'",
                                            alias
                                        ),
                                        help: "Please report this compiler bug.".to_string(),
                                    });
                                };
                                if !tmod.func_names.contains(name.as_str()) {
                                    return Err(Diag {
                                        file: file.to_string(),
                                        line: sp.line,
                                        col: sp.col,
                                        message: format!(
                                            "module '{}' has no function '{}'",
                                            alias, name
                                        ),
                                        help: "Check the function name in the imported file."
                                            .to_string(),
                                    });
                                }
                                if tmod.uses_pub && !tmod.pub_funcs.contains(name.as_str()) {
                                    return Err(Diag {
                                        file: file.to_string(),
                                        line: sp.line,
                                        col: sp.col,
                                        message: format!(
                                            "function '{}' in module '{}' is private",
                                            name, alias
                                        ),
                                        help: format!(
                                            "Mark it with `pub fun {}` to export it.",
                                            name
                                        ),
                                    });
                                }
                                let mangled = mangle(target_id, name);
                                callee.kind = ExprKind::Var(mangled);
                                return Ok(());
                            }
                        }
                        self.rewrite_expr(
                            file,
                            callee,
                            self_mod,
                            local_structs,
                            local_enums,
                            local_funcs,
                            aliases,
                        )
                    }
                    ExprKind::Var(name) => {
                        if !BUILTINS.contains(&name.as_str()) {
                            if let Some(mid) = self_mod {
                                if local_funcs.contains(name.as_str()) {
                                    *name = mangle(mid, name);
                                }
                            }
                        }
                        Ok(())
                    }
                    _ => self.rewrite_expr(
                        file,
                        callee,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    ),
                }
            }
            ExprKind::ArrayLit { elements } => {
                for el in elements {
                    self.rewrite_expr(
                        file,
                        el,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            ExprKind::MapLit { entries } => {
                for (k, v) in entries {
                    self.rewrite_expr(
                        file,
                        k,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                    self.rewrite_expr(
                        file,
                        v,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            ExprKind::Field { object, .. } => {
                if let ExprKind::Field {
                    object: inner_obj,
                    name: inner_name,
                } = &object.kind
                {
                    if let ExprKind::Var(alias) = &inner_obj.kind {
                        if aliases.contains_key(alias.as_str()) {
                            let mangled =
                                self.resolve_alias_type(file, e_span, alias, inner_name, aliases)?;
                            **object = Expr {
                                span: object.span,
                                kind: ExprKind::Var(mangled),
                            };
                            return Ok(());
                        }
                    }
                }
                if let ExprKind::Var(vname) = &mut object.kind {
                    if vname.contains('.') || vname.contains("__") {
                        self.rewrite_mangled_type_ref(
                            file,
                            object.span,
                            vname,
                            self_mod,
                            local_structs,
                            local_enums,
                            aliases,
                        )?;
                        return Ok(());
                    }
                    if let Some(mid) = self_mod {
                        if local_enums.contains(vname.as_str()) {
                            *vname = mangle(mid, vname);
                            return Ok(());
                        }
                    }
                }
                self.rewrite_expr(
                    file,
                    object,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )
            }
            ExprKind::Index { object, index } => {
                self.rewrite_expr(
                    file,
                    object,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                self.rewrite_expr(
                    file,
                    index,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )
            }
            ExprKind::Unary { operand, .. } => self.rewrite_expr(
                file,
                operand,
                self_mod,
                local_structs,
                local_enums,
                local_funcs,
                aliases,
            ),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.rewrite_expr(
                    file,
                    lhs,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                self.rewrite_expr(
                    file,
                    rhs,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )
            }
            ExprKind::Try { expr } => self.rewrite_expr(
                file,
                expr,
                self_mod,
                local_structs,
                local_enums,
                local_funcs,
                aliases,
            ),
            ExprKind::Or { expr, fallback } => {
                self.rewrite_expr(
                    file,
                    expr,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                self.rewrite_expr(
                    file,
                    fallback,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )
            }
            ExprKind::Catch { expr, body, .. } => {
                self.rewrite_expr(
                    file,
                    expr,
                    self_mod,
                    local_structs,
                    local_enums,
                    local_funcs,
                    aliases,
                )?;
                for st in body {
                    self.rewrite_stmt(
                        file,
                        st,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            ExprKind::Lambda { body, .. } => {
                for st in body {
                    self.rewrite_stmt(
                        file,
                        st,
                        self_mod,
                        local_structs,
                        local_enums,
                        local_funcs,
                        aliases,
                    )?;
                }
                Ok(())
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::Var(_) => Ok(()),
        }
    }
}

/// Replace whole-token occurrences of `needle` inside a mangled generic argument string,
/// skipping anything already mangled as `__m<digits>_...`.
fn replace_type_token(input: &str, needle: &str, replacement: &str) -> String {
    let bytes = input.as_bytes();
    let nbytes = needle.as_bytes();
    if nbytes.is_empty() || bytes.len() < nbytes.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + nbytes.len() <= bytes.len() && &bytes[i..i + nbytes.len()] == nbytes {
            let left_ok = i == 0 || bytes[i - 1] == b'_';
            let right_idx = i + nbytes.len();
            let right_ok = right_idx == bytes.len() || bytes[right_idx] == b'_';
            // Skip tokens already prefixed by `__m<digits>_`.
            let already_mangled = if i >= 4 && bytes[i - 1] == b'_' {
                let mut k = i - 1;
                while k > 0 && bytes[k - 1].is_ascii_digit() {
                    k -= 1;
                }
                k >= 3 && k < i - 1 && &bytes[k - 3..k] == b"__m"
            } else {
                false
            };
            if left_ok && right_ok && !already_mangled {
                out.push_str(replacement);
                i = right_idx;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn mangle(mod_id: usize, name: &str) -> String {
    format!("__m{mod_id}_{name}")
}

pub fn load_program(entry_path: &str, entry_source: &str) -> Result<Program, Diag> {
    let mut loader = Loader::new();
    loader.load_entry(entry_path, entry_source)
}
