//! Krell parser.
//!
//! Handwritten recursive descent parser with Pratt (precedence climbing)
//! expression parsing. Produces an AST of structs, functions, statements and
//! expressions. Never panics: all errors (including excessive nesting) are
//! returned as `Diagnostic`.

use lexer::Token;
use lexer::TokenKind;

/// Maximum nesting depth for blocks, types, and expressions to prevent
/// stack overflows on pathological input.
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeName {
    Int,
    Float,
    Bool,
    String,
    Ptr,
    Named(String),
    Generic(String, Vec<TypeName>),
    Qualified(String, String),
    Array(Box<TypeName>),
    Map(Box<TypeName>, Box<TypeName>),
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub ty: TypeName,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDef {
    pub name: String,
    pub name_span: Span,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub annotations: Vec<Annotation>,
    pub fields: Vec<StructField>,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Option<TypeName>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub name_span: Span,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub variants: Vec<EnumVariant>,
}

/// Deterministic mangled name for generic type instantiations (e.g. `Box[int]` -> `Box__int`).
pub fn mangle_type_name_arg(t: &TypeName) -> String {
    match t {
        TypeName::Int => "int".to_string(),
        TypeName::Float => "float".to_string(),
        TypeName::Bool => "bool".to_string(),
        TypeName::String => "string".to_string(),
        TypeName::Ptr => "ptr".to_string(),
        TypeName::Named(n) => n.clone(),
        TypeName::Generic(n, args) => {
            let parts: Vec<String> = args.iter().map(mangle_type_name_arg).collect();
            format!("{n}__{}", parts.join("_"))
        }
        TypeName::Qualified(m, n) => format!("{m}_{n}"),
        TypeName::Array(inner) => format!("arr_{}", mangle_type_name_arg(inner)),
        TypeName::Map(k, v) => format!(
            "map_{}_{}",
            mangle_type_name_arg(k),
            mangle_type_name_arg(v)
        ),
    }
}

#[derive(Debug, Clone)]
pub enum MatchPattern {
    EnumVariant {
        enum_name: String,
        variant: String,
        binding: Option<String>,
    },
    Int(i64),
    Str(String),
    Bool(bool),
    Wildcard,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: MatchPattern,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Var(String),
    StructLit {
        name: String,
        fields: Vec<(String, Expr, Span)>,
    },
    ArrayLit {
        elements: Vec<Expr>,
    },
    MapLit {
        entries: Vec<(Expr, Expr)>,
    },
    Field {
        object: Box<Expr>,
        name: String,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Try {
        expr: Box<Expr>,
    },
    Or {
        expr: Box<Expr>,
        fallback: Box<Expr>,
    },
    Catch {
        expr: Box<Expr>,
        err_name: String,
        err_span: Span,
        body: Vec<Stmt>,
    },
    Lambda {
        params: Vec<(String, TypeName, Span)>,
        ret: Option<TypeName>,
        body: Vec<Stmt>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Let {
        name: String,
        ty: Option<TypeName>,
        expr: Box<Expr>,
    },
    VarDecl {
        name: String,
        ty: Option<TypeName>,
        expr: Box<Expr>,
    },
    Assign {
        name: String,
        expr: Box<Expr>,
    },
    AssignPath {
        target: Box<Expr>,
        expr: Box<Expr>,
    },
    ExprStmt {
        expr: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then: Vec<Stmt>,
        else_branch: Option<Vec<Stmt>>,
    },
    Match {
        expr: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    While {
        cond: Box<Expr>,
        body: Vec<Stmt>,
    },
    ForIn {
        var_name: String,
        var_span: Span,
        iterable: Box<Expr>,
        body: Vec<Stmt>,
    },
    Return {
        expr: Option<Box<Expr>>,
    },
    Fail {
        expr: Box<Expr>,
    },
    Break,
    Continue,
}

#[derive(Debug, Clone)]
pub enum AnnValue {
    Int(i64),
    Size(u64),
    Str(String),
    Bool(bool),
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub span: Span,
    pub args: Vec<(String, Span, AnnValue, Span)>,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub name_span: Span,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub annotations: Vec<Annotation>,
    pub params: Vec<(String, TypeName, Span)>,
    pub ret: Option<TypeName>,
    pub is_fallible: bool,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub path: String,
    pub path_span: Span,
    pub alias: String,
    pub alias_span: Span,
}

#[derive(Debug, Clone)]
pub struct ExternFun {
    pub abi: String,
    pub name: String,
    pub name_span: Span,
    pub params: Vec<(String, TypeName, Span)>,
    pub ret: Option<TypeName>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<(String, TypeName, Span)>,
    pub ret: Option<TypeName>,
    pub is_fallible: bool,
}

#[derive(Debug, Clone)]
pub struct InterfaceDef {
    pub name: String,
    pub name_span: Span,
    pub methods: Vec<InterfaceMethod>,
}

#[derive(Debug, Clone)]
pub struct InterfaceImpl {
    pub iface: String,
    pub target: String,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct Program {
    pub imports: Vec<ImportDecl>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub interfaces: Vec<InterfaceDef>,
    pub impl_checks: Vec<InterfaceImpl>,
    pub extern_funs: Vec<ExternFun>,
    pub functions: Vec<Function>,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub message: String,
    pub line: usize,
    pub col: usize,
    pub help: String,
}

fn kind_name(kind: &TokenKind) -> &'static str {
    match kind {
        TokenKind::Int(_) => "integer",
        TokenKind::Size(_) => "size literal",
        TokenKind::Float(_) => "float",
        TokenKind::Str(_) => "string",
        TokenKind::Ident(_) => "identifier",
        TokenKind::KwFun => "keyword 'fun'",
        TokenKind::KwPub => "keyword 'pub'",
        TokenKind::KwLet => "keyword 'let'",
        TokenKind::KwVar => "keyword 'var'",
        TokenKind::KwIf => "keyword 'if'",
        TokenKind::KwElse => "keyword 'else'",
        TokenKind::KwWhile => "keyword 'while'",
        TokenKind::KwFor => "keyword 'for'",
        TokenKind::KwIn => "keyword 'in'",
        TokenKind::KwStruct => "keyword 'struct'",
        TokenKind::KwEnum => "keyword 'enum'",
        TokenKind::KwExtern => "keyword 'extern'",
        TokenKind::KwMatch => "keyword 'match'",
        TokenKind::KwReturn => "keyword 'return'",
        TokenKind::KwBreak => "keyword 'break'",
        TokenKind::KwContinue => "keyword 'continue'",
        TokenKind::KwFail => "keyword 'fail'",
        TokenKind::KwTry => "keyword 'try'",
        TokenKind::KwCatch => "keyword 'catch'",
        TokenKind::KwOr => "keyword 'or'",
        TokenKind::KwImport => "keyword 'import'",
        TokenKind::KwImpl => "keyword 'impl'",
        TokenKind::KwAs => "keyword 'as'",
        TokenKind::TypeInt => "type 'int'",
        TokenKind::TypeFloat => "type 'float'",
        TokenKind::TypeBool => "type 'bool'",
        TokenKind::TypeString => "type 'string'",
        TokenKind::True => "boolean literal 'true'",
        TokenKind::False => "boolean literal 'false'",
        TokenKind::Plus => "'+'",
        TokenKind::Minus => "'-'",
        TokenKind::Star => "'*'",
        TokenKind::Slash => "'/'",
        TokenKind::Percent => "'%'",
        TokenKind::Assign => "'='",
        TokenKind::Arrow => "'->'",
        TokenKind::FatArrow => "'=>'",
        TokenKind::EqEq => "'=='",
        TokenKind::NotEq => "'!='",
        TokenKind::Lt => "'<'",
        TokenKind::LtEq => "'<='",
        TokenKind::Gt => "'>'",
        TokenKind::GtEq => "'>='",
        TokenKind::AndAnd => "'&&'",
        TokenKind::OrOr => "'||'",
        TokenKind::Not => "'!'",
        TokenKind::LParen => "'('",
        TokenKind::RParen => "')'",
        TokenKind::LBrace => "'{'",
        TokenKind::RBrace => "'}'",
        TokenKind::LBracket => "'['",
        TokenKind::RBracket => "']'",
        TokenKind::Dot => "'.'",
        TokenKind::Comma => "','",
        TokenKind::Colon => "':'",
        TokenKind::At => "'@'",
        TokenKind::Eof => "end of file",
    }
}

fn is_lvalue(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Var(_) => true,
        ExprKind::Field { object, .. } => is_lvalue(object),
        ExprKind::Index { object, .. } => is_lvalue(object),
        _ => false,
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
    allow_struct_lit: bool,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }
    fn peek_next(&self) -> Option<&Token> {
        self.tokens.get(self.pos + 1)
    }
    fn peek_span(&self) -> Span {
        self.peek()
            .map(|t| Span::new(t.line, t.col))
            .unwrap_or(Span::new(1, 1))
    }
    fn advance(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }
    fn at(&self, kind: &TokenKind) -> bool {
        self.peek().map(|t| &t.kind == kind).unwrap_or(false)
    }
    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn err_at(&self, msg: &str) -> Diagnostic {
        let (line, col) = self.peek().map(|t| (t.line, t.col)).unwrap_or((1, 1));
        Diagnostic {
            message: msg.to_string(),
            line,
            col,
            help: "Check the syntax near this location.".to_string(),
        }
    }
    fn err_at_span(&self, sp: Span, msg: &str, help: &str) -> Diagnostic {
        Diagnostic {
            message: msg.to_string(),
            line: sp.line,
            col: sp.col,
            help: help.to_string(),
        }
    }
    fn with_depth<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<T, Diagnostic> {
        if self.depth >= MAX_DEPTH {
            let sp = self.peek_span();
            return Err(self.err_at_span(
                sp,
                "nesting is too deep",
                "Simplify or break up deeply nested blocks, types, or expressions.",
            ));
        }
        self.depth += 1;
        let res = f(self);
        self.depth -= 1;
        res
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<Token, Diagnostic> {
        if self.at(kind) {
            self.advance()
                .ok_or_else(|| self.err_at(&format!("expected {}", kind_name(kind))))
        } else {
            Err(self.err_at(&format!("expected {}", kind_name(kind))))
        }
    }
    fn expect_ident(&mut self) -> Result<(String, Span), Diagnostic> {
        match self.peek() {
            Some(t) => match &t.kind {
                TokenKind::Ident(name) => {
                    let name = name.clone();
                    let sp = Span::new(t.line, t.col);
                    self.advance();
                    Ok((name, sp))
                }
                _ => Err(self.err_at("expected identifier")),
            },
            None => Err(self.err_at("expected identifier")),
        }
    }
    fn expect_type(&mut self) -> Result<TypeName, Diagnostic> {
        self.with_depth(|p| {
            let Some(t) = p.peek().cloned() else {
                return Err(p.err_at("expected a type"));
            };
            match t.kind {
                TokenKind::TypeInt => {
                    p.advance();
                    Ok(TypeName::Int)
                }
                TokenKind::TypeFloat => {
                    p.advance();
                    Ok(TypeName::Float)
                }
                TokenKind::TypeBool => {
                    p.advance();
                    Ok(TypeName::Bool)
                }
                TokenKind::TypeString => {
                    p.advance();
                    Ok(TypeName::String)
                }
                TokenKind::Ident(name) => {
                    p.advance();
                    if name == "ptr" {
                        return Ok(TypeName::Ptr);
                    }
                    if name == "map" && p.eat(&TokenKind::LBracket) {
                        let key_ty = p.expect_type()?;
                        p.expect(&TokenKind::Comma)?;
                        let val_ty = p.expect_type()?;
                        p.expect(&TokenKind::RBracket)?;
                        return Ok(TypeName::Map(Box::new(key_ty), Box::new(val_ty)));
                    }
                    if p.eat(&TokenKind::LBracket) {
                        if p.at(&TokenKind::RBracket) {
                            return Err(p.err_at("generic type argument list cannot be empty"));
                        }
                        let mut args = Vec::new();
                        while !p.at(&TokenKind::RBracket) && !p.at(&TokenKind::Eof) {
                            args.push(p.expect_type()?);
                            if !p.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        p.expect(&TokenKind::RBracket)?;
                        return Ok(TypeName::Generic(name, args));
                    }
                    if p.eat(&TokenKind::Dot) {
                        let (member, _) = p.expect_ident()?;
                        if p.eat(&TokenKind::LBracket) {
                            if p.at(&TokenKind::RBracket) {
                                return Err(p.err_at("generic type argument list cannot be empty"));
                            }
                            let mut args = Vec::new();
                            while !p.at(&TokenKind::RBracket) && !p.at(&TokenKind::Eof) {
                                args.push(p.expect_type()?);
                                if !p.eat(&TokenKind::Comma) {
                                    break;
                                }
                            }
                            p.expect(&TokenKind::RBracket)?;
                            return Ok(TypeName::Generic(format!("{name}.{member}"), args));
                        }
                        return Ok(TypeName::Qualified(name, member));
                    }
                    Ok(TypeName::Named(name))
                }
                TokenKind::LBracket => {
                    p.advance();
                    let inner = p.expect_type()?;
                    p.expect(&TokenKind::RBracket)?;
                    Ok(TypeName::Array(Box::new(inner)))
                }
                _ => {
                    Err(p.err_at("expected a type (int, float, bool, string, struct name, or [T])"))
                }
            }
        })
    }

    fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let mut imports = Vec::new();
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let mut interfaces = Vec::new();
        let mut impl_checks = Vec::new();
        let mut extern_funs = Vec::new();
        let mut functions = Vec::new();
        while !self.at(&TokenKind::Eof) {
            if self.at(&TokenKind::KwImport) {
                if !structs.is_empty() || !enums.is_empty() || !functions.is_empty() {
                    return Err(
                        self.err_at("'import' declarations must appear at the top of the file")
                    );
                }
                imports.push(self.parse_import_decl()?);
            } else if self.at(&TokenKind::KwPub) {
                let pub_sp = self.peek_span();
                self.advance();
                if self.at(&TokenKind::KwStruct) {
                    let mut sd = self.parse_struct_def()?;
                    sd.is_pub = true;
                    structs.push(sd);
                } else if self.at(&TokenKind::KwEnum) {
                    let mut ed = self.parse_enum_def()?;
                    ed.is_pub = true;
                    enums.push(ed);
                } else if self.at(&TokenKind::KwFun) {
                    let mut f = self.parse_function()?;
                    f.is_pub = true;
                    functions.push(f);
                } else {
                    return Err(self.err_at_span(
                        pub_sp,
                        "expected 'fun', 'struct', or 'enum' after 'pub'",
                        "Use `pub fun ...`, `pub struct ...`, or `pub enum ...` to export a declaration.",
                    ));
                }
            } else if self.at(&TokenKind::KwStruct) {
                structs.push(self.parse_struct_def()?);
            } else if self.at(&TokenKind::KwEnum) {
                enums.push(self.parse_enum_def()?);
            } else if matches!(
                self.peek().map(|t| &t.kind),
                Some(TokenKind::Ident(s)) if s == "interface"
            ) {
                interfaces.push(self.parse_interface_def()?);
            } else if self.at(&TokenKind::KwImpl) {
                self.advance();
                let (first_name, first_sp) = self.expect_ident()?;
                let type_name = if self.eat(&TokenKind::KwFor) {
                    let (target, target_sp) = self.expect_ident()?;
                    impl_checks.push(InterfaceImpl {
                        iface: first_name,
                        target: target.clone(),
                        span: target_sp,
                    });
                    target
                } else {
                    let _ = first_sp;
                    first_name
                };
                self.expect(&TokenKind::LBrace)?;
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let is_pub = self.eat(&TokenKind::KwPub);
                    let mut f = self.parse_function_with_self(Some(&type_name))?;
                    f.is_pub = is_pub;
                    f.name = format!("{type_name}__{}", f.name);
                    functions.push(f);
                }
                self.expect(&TokenKind::RBrace)?;
            } else if self.at(&TokenKind::At) {
                let mut annotations = Vec::new();
                while self.at(&TokenKind::At) {
                    annotations.push(self.parse_annotation()?);
                }
                let is_pub = self.eat(&TokenKind::KwPub);
                if self.at(&TokenKind::KwStruct) {
                    if annotations.iter().all(|a| a.name == "derive") {
                        let mut sd = self.parse_struct_def()?;
                        sd.is_pub = is_pub;
                        sd.annotations = annotations;
                        structs.push(sd);
                        continue;
                    }
                    return Err(self.err_at_span(
                        annotations[0].span,
                        &format!(
                            "'@{}' annotations are only allowed on functions",
                            annotations[0].name
                        ),
                        "Move '@limit(...)' or '@allow(...)' above a 'fun' declaration; only '@derive(json)' is allowed on structs.",
                    ));
                }
                if !self.at(&TokenKind::KwFun) {
                    return Err(self.err_at_span(
                        self.peek_span(),
                        "expected 'fun' after annotation",
                        "Place '@limit(...)' directly above a function definition.",
                    ));
                }
                let mut f = self.parse_function()?;
                f.is_pub = is_pub;
                f.annotations = annotations;
                functions.push(f);
            } else if self.at(&TokenKind::KwExtern) {
                extern_funs.push(self.parse_extern_fun()?);
            } else if self.at(&TokenKind::KwFun) {
                functions.push(self.parse_function()?);
            } else {
                return Err(self.err_at(
                    "expected 'import', 'extern', 'fun', 'struct', or 'enum' at top level",
                ));
            }
        }
        Ok(Program {
            imports,
            structs,
            enums,
            interfaces,
            impl_checks,
            extern_funs,
            functions,
        })
    }

    fn parse_interface_def(&mut self) -> Result<InterfaceDef, Diagnostic> {
        let (_, _) = self.expect_ident()?; // contextual 'interface'
        let (name, name_span) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut methods = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            self.expect(&TokenKind::KwFun)?;
            let (mname, mspan) = self.expect_ident()?;
            self.expect(&TokenKind::LParen)?;
            let mut params = Vec::new();
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                let (pname, pspan) = self.expect_ident()?;
                let pty = if pname == "self" && !self.at(&TokenKind::Colon) {
                    TypeName::Named("Self".to_string())
                } else {
                    self.expect(&TokenKind::Colon)?;
                    self.expect_type()?
                };
                params.push((pname, pty, pspan));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen)?;
            let mut ret = None;
            let mut is_fallible = false;
            if self.eat(&TokenKind::Arrow) {
                if self.eat(&TokenKind::Not) {
                    is_fallible = true;
                } else {
                    ret = Some(self.expect_type()?);
                    if self.eat(&TokenKind::Not) {
                        is_fallible = true;
                    }
                }
            }
            methods.push(InterfaceMethod {
                name: mname,
                name_span: mspan,
                params,
                ret,
                is_fallible,
            });
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(InterfaceDef {
            name,
            name_span,
            methods,
        })
    }

    fn parse_extern_fun(&mut self) -> Result<ExternFun, Diagnostic> {
        let start = self.peek_span();
        self.expect(&TokenKind::KwExtern)?;
        let abi = match self.peek().cloned() {
            Some(Token {
                kind: TokenKind::Str(s),
                ..
            }) => {
                self.advance();
                s
            }
            _ => {
                return Err(self.err_at_span(
                    self.peek_span(),
                    "expected ABI string literal (such as \"C\") after 'extern'",
                    "Write `extern \"C\" fun name(x: int) -> int`.",
                ));
            }
        };
        if abi != "C" {
            return Err(self.err_at_span(
                start,
                &format!("unsupported extern ABI \"{abi}\""),
                "Only `extern \"C\"` is currently supported.",
            ));
        }
        self.expect(&TokenKind::KwFun)?;
        let (name, name_span) = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                let (pname, pspan) = self.expect_ident()?;
                self.expect(&TokenKind::Colon)?;
                let pty = self.expect_type()?;
                params.push((pname, pty, pspan));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen)?;
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.expect_type()?)
        } else {
            None
        };
        if self.at(&TokenKind::Not) {
            return Err(self.err_at_span(
                self.peek_span(),
                "extern \"C\" functions cannot be marked fallible ('!')",
                "Remove `!`; Krell does not pass its hidden error pointer to C ABI functions.",
            ));
        }
        Ok(ExternFun {
            abi,
            name,
            name_span,
            params,
            ret,
            span: start,
        })
    }

    fn parse_optional_type_params(&mut self) -> Result<Vec<String>, Diagnostic> {
        let mut type_params = Vec::new();
        if self.eat(&TokenKind::LBracket) {
            if self.at(&TokenKind::RBracket) {
                return Err(self.err_at("type parameter list cannot be empty"));
            }
            while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
                let (tp, tpspan) = self.expect_ident()?;
                if type_params.contains(&tp) {
                    return Err(self.err_at_span(
                        tpspan,
                        &format!("duplicate type parameter '{}'", tp),
                        "Give each type parameter a unique name.",
                    ));
                }
                type_params.push(tp);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket)?;
        }
        Ok(type_params)
    }

    fn try_parse_generic_args(&mut self) -> Option<Vec<TypeName>> {
        if !self.at(&TokenKind::LBracket) {
            return None;
        }
        let saved = self.pos;
        self.advance(); // '['
        if self.at(&TokenKind::RBracket) {
            self.pos = saved;
            return None;
        }
        let mut args = Vec::new();
        while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
            match self.expect_type() {
                Ok(ty) => args.push(ty),
                Err(_) => {
                    self.pos = saved;
                    return None;
                }
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if !self.eat(&TokenKind::RBracket) || args.is_empty() {
            self.pos = saved;
            return None;
        }
        Some(args)
    }

    fn parse_enum_def(&mut self) -> Result<EnumDef, Diagnostic> {
        self.expect(&TokenKind::KwEnum)?;
        let (name, name_span) = self.expect_ident()?;
        let type_params = self.parse_optional_type_params()?;
        self.expect(&TokenKind::LBrace)?;
        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let (vname, vspan) = self.expect_ident()?;
            let payload = if self.eat(&TokenKind::LParen) {
                let pty = self.expect_type()?;
                self.expect(&TokenKind::RParen)?;
                Some(pty)
            } else {
                None
            };
            variants.push(EnumVariant {
                name: vname,
                payload,
                span: vspan,
            });
            self.eat(&TokenKind::Comma);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(EnumDef {
            name,
            name_span,
            is_pub: false,
            type_params,
            variants,
        })
    }

    fn parse_match_stmt(&mut self, sp: Span) -> Result<Stmt, Diagnostic> {
        let expr = Box::new(self.parse_expr_no_struct()?);
        self.expect(&TokenKind::LBrace)?;
        let mut arms = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let arm_sp = self.peek_span();
            let pattern = if let Some(TokenKind::Ident(s)) = self.peek().map(|t| t.kind.clone()) {
                if s == "_" {
                    self.advance();
                    MatchPattern::Wildcard
                } else {
                    let name = s;
                    self.advance();
                    let (enum_name, variant) = if let Some(args) = self.try_parse_generic_args() {
                        let parts: Vec<String> = args.iter().map(mangle_type_name_arg).collect();
                        self.expect(&TokenKind::Dot)?;
                        let (variant, _) = self.expect_ident()?;
                        (format!("{name}__{}", parts.join("_")), variant)
                    } else {
                        self.expect(&TokenKind::Dot)?;
                        let (first, _) = self.expect_ident()?;
                        if let Some(args) = self.try_parse_generic_args() {
                            let parts: Vec<String> =
                                args.iter().map(mangle_type_name_arg).collect();
                            self.expect(&TokenKind::Dot)?;
                            let (variant, _) = self.expect_ident()?;
                            (format!("{name}.{first}__{}", parts.join("_")), variant)
                        } else if self.eat(&TokenKind::Dot) {
                            let (variant, _) = self.expect_ident()?;
                            (format!("{name}.{first}"), variant)
                        } else {
                            (name, first)
                        }
                    };
                    let binding = if self.eat(&TokenKind::LParen) {
                        let (bname, _) = self.expect_ident()?;
                        self.expect(&TokenKind::RParen)?;
                        Some(bname)
                    } else {
                        None
                    };
                    MatchPattern::EnumVariant {
                        enum_name,
                        variant,
                        binding,
                    }
                }
            } else if let Some(TokenKind::Int(n)) = self.peek().map(|t| t.kind.clone()) {
                self.advance();
                MatchPattern::Int(n)
            } else if self.eat(&TokenKind::Minus) {
                if let Some(TokenKind::Int(n)) = self.peek().map(|t| t.kind.clone()) {
                    self.advance();
                    MatchPattern::Int(-n)
                } else {
                    return Err(self.err_at("expected integer after '-' in match pattern"));
                }
            } else if let Some(TokenKind::Str(s)) = self.peek().map(|t| t.kind.clone()) {
                self.advance();
                MatchPattern::Str(s)
            } else if self.eat(&TokenKind::True) {
                MatchPattern::Bool(true)
            } else if self.eat(&TokenKind::False) {
                MatchPattern::Bool(false)
            } else {
                return Err(self.err_at("expected match pattern (Enum.Variant, literal, or '_')"));
            };
            self.expect(&TokenKind::FatArrow)?;
            let body = if self.at(&TokenKind::LBrace) {
                self.parse_block()?
            } else {
                vec![self.parse_stmt()?]
            };
            self.eat(&TokenKind::Comma);
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_sp,
            });
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(Stmt {
            kind: StmtKind::Match { expr, arms },
            span: sp,
        })
    }

    fn parse_import_decl(&mut self) -> Result<ImportDecl, Diagnostic> {
        self.expect(&TokenKind::KwImport)?;
        let path_span = self.peek_span();
        let path = match self.peek().cloned() {
            Some(Token {
                kind: TokenKind::Str(s),
                ..
            }) => {
                self.advance();
                s
            }
            _ => return Err(self.err_at("expected string path after 'import'")),
        };
        let (alias, alias_span) = if self.eat(&TokenKind::KwAs) {
            self.expect_ident()?
        } else {
            let stem = std::path::Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    self.err_at_span(
                        path_span,
                        "could not derive module name from import path",
                        "Add an explicit alias like `import \"...\" as name`.",
                    )
                })?
                .to_string();
            (stem, path_span)
        };
        Ok(ImportDecl {
            path,
            path_span,
            alias,
            alias_span,
        })
    }

    fn parse_struct_def(&mut self) -> Result<StructDef, Diagnostic> {
        self.expect(&TokenKind::KwStruct)?;
        let (name, name_span) = self.expect_ident()?;
        let type_params = self.parse_optional_type_params()?;
        self.expect(&TokenKind::LBrace)?;
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let (fname, fspan) = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let fty = self.expect_type()?;
            fields.push(StructField {
                name: fname,
                ty: fty,
                span: fspan,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(StructDef {
            name,
            name_span,
            is_pub: false,
            type_params,
            annotations: Vec::new(),
            fields,
        })
    }

    fn parse_annotation(&mut self) -> Result<Annotation, Diagnostic> {
        let sp = self.peek_span();
        self.expect(&TokenKind::At)?;
        let (name, name_span) = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;
        let mut args = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let (mut kname, kspan) = self.expect_ident()?;
            while self.eat(&TokenKind::Dot) {
                let (part, _) = self.expect_ident()?;
                kname.push('.');
                kname.push_str(&part);
            }
            if name == "derive" && !self.at(&TokenKind::Colon) {
                args.push((kname, kspan, AnnValue::Bool(true), kspan));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            self.expect(&TokenKind::Colon)?;
            let vspan = self.peek_span();
            let val = match self.peek().cloned() {
                Some(Token {
                    kind: TokenKind::Int(n),
                    ..
                }) => {
                    self.advance();
                    AnnValue::Int(n)
                }
                Some(Token {
                    kind: TokenKind::Size(n),
                    ..
                }) => {
                    self.advance();
                    AnnValue::Size(n)
                }
                Some(Token {
                    kind: TokenKind::Str(s),
                    ..
                }) => {
                    self.advance();
                    AnnValue::Str(s)
                }
                Some(Token {
                    kind: TokenKind::True,
                    ..
                }) => {
                    self.advance();
                    AnnValue::Bool(true)
                }
                Some(Token {
                    kind: TokenKind::False,
                    ..
                }) => {
                    self.advance();
                    AnnValue::Bool(false)
                }
                Some(Token {
                    kind: TokenKind::Minus,
                    ..
                }) => {
                    self.advance();
                    match self.peek().cloned() {
                        Some(Token {
                            kind: TokenKind::Int(n),
                            ..
                        }) => {
                            self.advance();
                            AnnValue::Int(-n)
                        }
                        _ => {
                            return Err(self.err_at_span(
                                vspan,
                                "expected a constant integer or size literal in annotation",
                                "Use a positive number like `steps: 1_000_000` or `memory: 64MB`.",
                            ));
                        }
                    }
                }
                _ => {
                    return Err(self.err_at_span(
                        vspan,
                        "expected a constant integer, size, string, or bool literal in annotation",
                        "Example: `@limit(steps: 1_000_000)` or `@allow(fs.read: \"data/\", net: false)`.",
                    ));
                }
            };
            args.push((kname, kspan, val, vspan));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;
        let _ = name_span;
        Ok(Annotation {
            name,
            span: sp,
            args,
        })
    }

    fn parse_function(&mut self) -> Result<Function, Diagnostic> {
        self.parse_function_with_self(None)
    }

    fn parse_function_with_self(
        &mut self,
        self_type: Option<&str>,
    ) -> Result<Function, Diagnostic> {
        self.expect(&TokenKind::KwFun)?;
        let (name, name_span) = self.expect_ident()?;
        let mut type_params = Vec::new();
        if self.eat(&TokenKind::LBracket) {
            if self.at(&TokenKind::RBracket) {
                return Err(self.err_at_span(
                    self.peek_span(),
                    "generic type parameter list cannot be empty",
                    "Add at least one type parameter like `fun id[T](x: T) -> T`.",
                ));
            }
            loop {
                let (tp, tpspan) = self.expect_ident()?;
                if type_params.contains(&tp) {
                    return Err(self.err_at_span(
                        tpspan,
                        &format!("duplicate type parameter '{tp}'"),
                        "Give each type parameter in `[...]` a unique name.",
                    ));
                }
                type_params.push(tp);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.at(&TokenKind::RBracket) {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket)?;
        }
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                let (pname, pspan) = self.expect_ident()?;
                let pty = if params.is_empty() && pname == "self" && !self.at(&TokenKind::Colon) {
                    if let Some(st) = self_type {
                        TypeName::Named(st.to_string())
                    } else {
                        self.expect(&TokenKind::Colon)?;
                        self.expect_type()?
                    }
                } else {
                    self.expect(&TokenKind::Colon)?;
                    self.expect_type()?
                };
                params.push((pname, pty, pspan));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.at(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen)?;
        let mut ret = None;
        let mut is_fallible = false;
        if self.eat(&TokenKind::Arrow) {
            if self.eat(&TokenKind::Not) {
                is_fallible = true;
            } else {
                ret = Some(self.expect_type()?);
                is_fallible = self.eat(&TokenKind::Not);
            }
        }
        let body = self.parse_block()?;
        Ok(Function {
            name,
            name_span,
            is_pub: false,
            type_params,
            annotations: Vec::new(),
            params,
            ret,
            is_fallible,
            body,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.with_depth(|p| {
            p.expect(&TokenKind::LBrace)?;
            let mut stmts = Vec::new();
            while !p.at(&TokenKind::RBrace) && !p.at(&TokenKind::Eof) {
                stmts.push(p.parse_stmt()?);
            }
            p.expect(&TokenKind::RBrace)?;
            Ok(stmts)
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let sp = self.peek_span();
        if self.eat(&TokenKind::KwLet) {
            let (name, _) = self.expect_ident()?;
            let ty = if self.eat(&TokenKind::Colon) {
                Some(self.expect_type()?)
            } else {
                None
            };
            self.expect(&TokenKind::Assign)?;
            let expr = Box::new(self.parse_expr()?);
            return Ok(Stmt {
                kind: StmtKind::Let { name, ty, expr },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwVar) {
            let (name, _) = self.expect_ident()?;
            let ty = if self.eat(&TokenKind::Colon) {
                Some(self.expect_type()?)
            } else {
                None
            };
            self.expect(&TokenKind::Assign)?;
            let expr = Box::new(self.parse_expr()?);
            return Ok(Stmt {
                kind: StmtKind::VarDecl { name, ty, expr },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwMatch) {
            return self.parse_match_stmt(sp);
        }
        if self.eat(&TokenKind::KwIf) {
            let mut branches = Vec::new();
            let cond = Box::new(self.parse_expr_no_struct()?);
            let then = self.parse_block()?;
            branches.push((sp, cond, then));
            let mut final_else: Option<Vec<Stmt>> = None;
            while self.eat(&TokenKind::KwElse) {
                if self.eat(&TokenKind::KwMatch) {
                    return self.parse_match_stmt(sp);
                }
                if self.eat(&TokenKind::KwIf) {
                    let elif_sp = self.peek_span();
                    let elif_cond = Box::new(self.parse_expr_no_struct()?);
                    let elif_then = self.parse_block()?;
                    branches.push((elif_sp, elif_cond, elif_then));
                } else {
                    final_else = Some(self.parse_block()?);
                    break;
                }
            }
            let mut acc = final_else;
            while let Some((b_sp, b_cond, b_then)) = branches.pop() {
                let node = Stmt {
                    kind: StmtKind::If {
                        cond: b_cond,
                        then: b_then,
                        else_branch: acc,
                    },
                    span: b_sp,
                };
                if branches.is_empty() {
                    return Ok(node);
                }
                acc = Some(vec![node]);
            }
            unreachable!("branches is non-empty");
        }
        if self.eat(&TokenKind::KwWhile) {
            let cond = Box::new(self.parse_expr_no_struct()?);
            let body = self.parse_block()?;
            return Ok(Stmt {
                kind: StmtKind::While { cond, body },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwFor) {
            let (var_name, var_span) = self.expect_ident()?;
            self.expect(&TokenKind::KwIn)?;
            let iterable = Box::new(self.parse_expr_no_struct()?);
            let body = self.parse_block()?;
            return Ok(Stmt {
                kind: StmtKind::ForIn {
                    var_name,
                    var_span,
                    iterable,
                    body,
                },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwBreak) {
            return Ok(Stmt {
                kind: StmtKind::Break,
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwContinue) {
            return Ok(Stmt {
                kind: StmtKind::Continue,
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwFail) {
            let expr = Box::new(self.parse_expr()?);
            return Ok(Stmt {
                kind: StmtKind::Fail { expr },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwReturn) {
            let expr = if self.starts_expression() {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            return Ok(Stmt {
                kind: StmtKind::Return { expr },
                span: sp,
            });
        }

        let expr = self.parse_expr()?;
        if self.eat(&TokenKind::Assign) {
            if !is_lvalue(&expr) {
                return Err(self.err_at_span(
                    expr.span,
                    "invalid assignment target",
                    "Only a variable, struct field (p.x), or array element (xs[i]) can be assigned to.",
                ));
            }
            let rhs = Box::new(self.parse_expr()?);
            if let ExprKind::Var(name) = expr.kind {
                return Ok(Stmt {
                    kind: StmtKind::Assign { name, expr: rhs },
                    span: sp,
                });
            }
            return Ok(Stmt {
                kind: StmtKind::AssignPath {
                    target: Box::new(expr),
                    expr: rhs,
                },
                span: sp,
            });
        }
        Ok(Stmt {
            kind: StmtKind::ExprStmt {
                expr: Box::new(expr),
            },
            span: sp,
        })
    }

    fn starts_expression(&self) -> bool {
        matches!(
            self.peek().map(|t| &t.kind),
            Some(
                TokenKind::Int(_)
                    | TokenKind::Float(_)
                    | TokenKind::Str(_)
                    | TokenKind::Ident(_)
                    | TokenKind::True
                    | TokenKind::False
                    | TokenKind::Minus
                    | TokenKind::Not
                    | TokenKind::KwTry
                    | TokenKind::LParen
                    | TokenKind::LBracket
                    | TokenKind::LBrace
            )
        )
    }

    fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        let prev = self.allow_struct_lit;
        self.allow_struct_lit = true;
        let res = self.with_depth(|p| p.parse_error_handle());
        self.allow_struct_lit = prev;
        res
    }

    fn parse_expr_no_struct(&mut self) -> Result<Expr, Diagnostic> {
        let prev = self.allow_struct_lit;
        self.allow_struct_lit = false;
        let res = self.with_depth(|p| p.parse_error_handle());
        self.allow_struct_lit = prev;
        res
    }

    fn parse_error_handle(&mut self) -> Result<Expr, Diagnostic> {
        let lhs = self.parse_binary(1)?;
        if self.eat(&TokenKind::KwOr) {
            let sp = self.peek_span();
            let fallback = Box::new(self.with_depth(|p| p.parse_error_handle())?);
            return Ok(Expr {
                span: sp,
                kind: ExprKind::Or {
                    expr: Box::new(lhs),
                    fallback,
                },
            });
        }
        if self.eat(&TokenKind::KwCatch) {
            let (err_name, err_span) = self.expect_ident()?;
            let body = self.parse_block()?;
            let lhs_span = lhs.span;
            return Ok(Expr {
                span: lhs_span,
                kind: ExprKind::Catch {
                    expr: Box::new(lhs),
                    err_name,
                    err_span,
                    body,
                },
            });
        }
        Ok(lhs)
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, Diagnostic> {
        let mut lhs = self.parse_unary()?;
        while let Some(t) = self.peek() {
            let (op, prec) = match &t.kind {
                TokenKind::OrOr => (BinOp::Or, 1u8),
                TokenKind::AndAnd => (BinOp::And, 2),
                TokenKind::EqEq => (BinOp::Eq, 3),
                TokenKind::NotEq => (BinOp::Ne, 3),
                TokenKind::Lt => (BinOp::Lt, 3),
                TokenKind::LtEq => (BinOp::Le, 3),
                TokenKind::Gt => (BinOp::Gt, 3),
                TokenKind::GtEq => (BinOp::Ge, 3),
                TokenKind::Plus => (BinOp::Add, 4),
                TokenKind::Minus => (BinOp::Sub, 4),
                TokenKind::Star => (BinOp::Mul, 5),
                TokenKind::Slash => (BinOp::Div, 5),
                TokenKind::Percent => (BinOp::Rem, 5),
                _ => break,
            };
            if prec < min_prec {
                break;
            }
            let op_span = Span::new(t.line, t.col);
            self.advance();
            let rhs = self.parse_binary(prec + 1)?;
            lhs = Expr {
                span: op_span,
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        match self.peek() {
            Some(t) if t.kind == TokenKind::Minus => {
                let sp = Span::new(t.line, t.col);
                self.advance();
                let operand = Box::new(self.with_depth(|p| p.parse_unary())?);
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand,
                    },
                })
            }
            Some(t) if t.kind == TokenKind::KwTry => {
                let sp = Span::new(t.line, t.col);
                self.advance();
                let operand = Box::new(self.with_depth(|p| p.parse_unary())?);
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Try { expr: operand },
                })
            }
            Some(t) if t.kind == TokenKind::Not => {
                let sp = Span::new(t.line, t.col);
                self.advance();
                let operand = Box::new(self.with_depth(|p| p.parse_unary())?);
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        operand,
                    },
                })
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.at(&TokenKind::LParen) {
                let sp = self.peek_span();
                self.advance(); // (
                let mut args = Vec::new();
                if !self.at(&TokenKind::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.at(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RParen)?;
                expr = Expr {
                    span: sp,
                    kind: ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    },
                };
            } else if self.at(&TokenKind::Dot) {
                let sp = self.peek_span();
                self.advance(); // .
                let (name, _) = self.expect_ident()?;
                expr = Expr {
                    span: sp,
                    kind: ExprKind::Field {
                        object: Box::new(expr),
                        name,
                    },
                };
            } else if self.at(&TokenKind::LBracket) {
                let sp = self.peek_span();
                self.advance(); // [
                let index = Box::new(self.parse_expr()?);
                self.expect(&TokenKind::RBracket)?;
                expr = Expr {
                    span: sp,
                    kind: ExprKind::Index {
                        object: Box::new(expr),
                        index,
                    },
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, Diagnostic> {
        let t = self
            .peek()
            .cloned()
            .ok_or_else(|| self.err_at("expected expression"))?;
        let sp = Span::new(t.line, t.col);
        match t.kind {
            TokenKind::Int(v) => {
                self.advance();
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Int(v),
                })
            }
            TokenKind::Float(v) => {
                self.advance();
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Float(v),
                })
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Str(s),
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Bool(true),
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Bool(false),
                })
            }
            TokenKind::KwFun => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let mut params = Vec::new();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    let (pname, pspan) = self.expect_ident()?;
                    self.expect(&TokenKind::Colon)?;
                    let pty = self.expect_type()?;
                    params.push((pname, pty, pspan));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                let ret = if self.eat(&TokenKind::Arrow) {
                    Some(self.expect_type()?)
                } else {
                    None
                };
                let body = self.parse_block()?;
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Lambda { params, ret, body },
                })
            }
            TokenKind::Ident(name) => {
                if self.allow_struct_lit
                    && matches!(self.peek_next().map(|n| &n.kind), Some(TokenKind::Dot))
                    && matches!(
                        self.tokens.get(self.pos + 2).map(|n| &n.kind),
                        Some(TokenKind::Ident(_))
                    )
                    && matches!(
                        self.tokens.get(self.pos + 3).map(|n| &n.kind),
                        Some(TokenKind::LBrace)
                    )
                {
                    self.advance(); // mod
                    self.advance(); // .
                    let (sname, _) = self.expect_ident()?;
                    self.expect(&TokenKind::LBrace)?;
                    let mut fields = Vec::new();
                    while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                        let (fname, fspan) = self.expect_ident()?;
                        self.expect(&TokenKind::Colon)?;
                        let fexpr = self.parse_expr()?;
                        fields.push((fname, fexpr, fspan));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RBrace)?;
                    return Ok(Expr {
                        span: sp,
                        kind: ExprKind::StructLit {
                            name: format!("{name}.{sname}"),
                            fields,
                        },
                    });
                }
                if matches!(self.peek_next().map(|n| &n.kind), Some(TokenKind::Dot)) {
                    let saved = self.pos;
                    self.advance(); // alias
                    self.advance(); // '.'
                    if let Some(TokenKind::Ident(member)) = self.peek().map(|t| t.kind.clone()) {
                        self.advance(); // member
                        if let Some(args) = self.try_parse_generic_args() {
                            let parts: Vec<String> =
                                args.iter().map(mangle_type_name_arg).collect();
                            let mangled = format!("{name}.{member}__{}", parts.join("_"));
                            if self.allow_struct_lit && self.eat(&TokenKind::LBrace) {
                                let mut fields = Vec::new();
                                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                                    let (fname, fspan) = self.expect_ident()?;
                                    self.expect(&TokenKind::Colon)?;
                                    let fexpr = self.parse_expr()?;
                                    fields.push((fname, fexpr, fspan));
                                    if !self.eat(&TokenKind::Comma) {
                                        break;
                                    }
                                }
                                self.expect(&TokenKind::RBrace)?;
                                return Ok(Expr {
                                    span: sp,
                                    kind: ExprKind::StructLit {
                                        name: mangled,
                                        fields,
                                    },
                                });
                            }
                            if self.eat(&TokenKind::Dot) {
                                let (variant, _) = self.expect_ident()?;
                                return Ok(Expr {
                                    span: sp,
                                    kind: ExprKind::Field {
                                        object: Box::new(Expr {
                                            span: sp,
                                            kind: ExprKind::Var(mangled),
                                        }),
                                        name: variant,
                                    },
                                });
                            }
                        }
                    }
                    self.pos = saved;
                }
                if self.allow_struct_lit
                    && matches!(self.peek_next().map(|n| &n.kind), Some(TokenKind::LBracket))
                {
                    let saved = self.pos;
                    self.advance(); // ident
                    if let Some(args) = self.try_parse_generic_args() {
                        let parts: Vec<String> = args.iter().map(mangle_type_name_arg).collect();
                        let mangled = format!("{name}__{}", parts.join("_"));
                        if self.eat(&TokenKind::LBrace) {
                            let mut fields = Vec::new();
                            while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                                let (fname, fspan) = self.expect_ident()?;
                                self.expect(&TokenKind::Colon)?;
                                let fexpr = self.parse_expr()?;
                                fields.push((fname, fexpr, fspan));
                                if !self.eat(&TokenKind::Comma) {
                                    break;
                                }
                            }
                            self.expect(&TokenKind::RBrace)?;
                            return Ok(Expr {
                                span: sp,
                                kind: ExprKind::StructLit {
                                    name: mangled,
                                    fields,
                                },
                            });
                        }
                        if self.eat(&TokenKind::Dot) {
                            let (variant, _) = self.expect_ident()?;
                            return Ok(Expr {
                                span: sp,
                                kind: ExprKind::Field {
                                    object: Box::new(Expr {
                                        span: sp,
                                        kind: ExprKind::Var(mangled),
                                    }),
                                    name: variant,
                                },
                            });
                        }
                    }
                    self.pos = saved;
                }
                if self.allow_struct_lit
                    && matches!(self.peek_next().map(|n| &n.kind), Some(TokenKind::LBrace))
                {
                    self.advance(); // ident
                    self.expect(&TokenKind::LBrace)?;
                    let mut fields = Vec::new();
                    while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                        let (fname, fspan) = self.expect_ident()?;
                        self.expect(&TokenKind::Colon)?;
                        let fexpr = self.parse_expr()?;
                        fields.push((fname, fexpr, fspan));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RBrace)?;
                    Ok(Expr {
                        span: sp,
                        kind: ExprKind::StructLit { name, fields },
                    })
                } else {
                    self.advance();
                    Ok(Expr {
                        span: sp,
                        kind: ExprKind::Var(name),
                    })
                }
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elements = Vec::new();
                while !self.at(&TokenKind::RBracket) && !self.at(&TokenKind::Eof) {
                    elements.push(self.parse_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::ArrayLit { elements },
                })
            }
            TokenKind::LBrace => {
                self.advance();
                let mut entries = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let k = self.parse_expr()?;
                    self.expect(&TokenKind::Colon)?;
                    let v = self.parse_expr()?;
                    entries.push((k, v));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace)?;
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::MapLit { entries },
                })
            }
            TokenKind::LParen => {
                self.advance();
                let e = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(e)
            }
            _ => Err(self.err_at("expected expression")),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
const PARSER_STACK_SIZE: usize = 8 * 1024 * 1024;

pub fn parse(tokens: &[Token]) -> Result<Program, Diagnostic> {
    #[cfg(target_arch = "wasm32")]
    {
        let mut p = Parser {
            tokens,
            pos: 0,
            depth: 0,
            allow_struct_lit: true,
        };
        return p.parse_program();
    }
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name("krell-parser".to_string())
            .stack_size(PARSER_STACK_SIZE)
            .spawn_scoped(scope, || {
                let mut p = Parser {
                    tokens,
                    pos: 0,
                    depth: 0,
                    allow_struct_lit: true,
                };
                p.parse_program()
            })
            .map_err(|e| Diagnostic {
                message: format!("failed to spawn parser thread: {e}"),
                line: 1,
                col: 1,
                help: "Retry compiling this file.".to_string(),
            })?;
        handle.join().unwrap_or_else(|_| {
            Err(Diagnostic {
                message: "parser encountered an unexpected internal error".to_string(),
                line: 1,
                col: 1,
                help: "Please report this bug with the input file.".to_string(),
            })
        })
    })
}
