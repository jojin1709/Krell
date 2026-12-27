//! Kestrel parser.
//!
//! Handwritten recursive descent parser with Pratt (precedence climbing)
//! expression parsing. Produces an AST of functions, statements and
//! expressions. Never panics: all errors are returned as `Diagnostic`.

use lexer::Token;
use lexer::TokenKind;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeName {
    Int,
    Float,
    Bool,
    String,
}

impl TypeName {
    fn from_kind(kind: &TokenKind) -> Option<TypeName> {
        match kind {
            TokenKind::TypeInt => Some(TypeName::Int),
            TokenKind::TypeFloat => Some(TypeName::Float),
            TokenKind::TypeBool => Some(TypeName::Bool),
            TokenKind::TypeString => Some(TypeName::String),
            _ => None,
        }
    }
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
        expr: Box<Expr>,
    },
    VarDecl {
        name: String,
        expr: Box<Expr>,
    },
    Assign {
        name: String,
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
    While {
        cond: Box<Expr>,
        body: Vec<Stmt>,
    },
    Return {
        expr: Option<Box<Expr>>,
    },
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<(String, TypeName, Span)>,
    pub ret: Option<TypeName>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, Default)]
pub struct Program {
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
        TokenKind::Float(_) => "float",
        TokenKind::Str(_) => "string",
        TokenKind::Ident(_) => "identifier",
        TokenKind::KwFun => "keyword 'fun'",
        TokenKind::KwLet => "keyword 'let'",
        TokenKind::KwVar => "keyword 'var'",
        TokenKind::KwIf => "keyword 'if'",
        TokenKind::KwElse => "keyword 'else'",
        TokenKind::KwWhile => "keyword 'while'",
        TokenKind::KwFor => "keyword 'for'",
        TokenKind::KwIn => "keyword 'in'",
        TokenKind::KwStruct => "keyword 'struct'",
        TokenKind::KwReturn => "keyword 'return'",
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
        TokenKind::EqEq => "'=='",
        TokenKind::NotEq => "'!='",
        TokenKind::Lt => "'<'",
        TokenKind::LtEq => "'<='",
        TokenKind::Gt => "'>'",
        TokenKind::GtEq => "'>='",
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
        TokenKind::Eof => "end of file",
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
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
    fn expect(&mut self, kind: &TokenKind) -> Result<Token, Diagnostic> {
        if self.at(kind) {
            Ok(self.advance().unwrap())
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
        if let Some(t) = self.peek() {
            if let Some(ty) = TypeName::from_kind(&t.kind) {
                self.advance();
                return Ok(ty);
            }
        }
        Err(self.err_at("expected a type (int, float, bool, string)"))
    }

    fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let mut functions = Vec::new();
        while !self.at(&TokenKind::Eof) {
            functions.push(self.parse_function()?);
        }
        Ok(Program { functions })
    }

    fn parse_function(&mut self) -> Result<Function, Diagnostic> {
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
        let mut ret = None;
        if self.eat(&TokenKind::Arrow) {
            ret = Some(self.expect_type()?);
        }
        let body = self.parse_block()?;
        Ok(Function {
            name,
            name_span,
            params,
            ret,
            body,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let sp = self.peek_span();
        if self.eat(&TokenKind::KwLet) {
            let (name, _) = self.expect_ident()?;
            self.expect(&TokenKind::Assign)?;
            let expr = Box::new(self.parse_expr()?);
            return Ok(Stmt {
                kind: StmtKind::Let { name, expr },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwVar) {
            let (name, _) = self.expect_ident()?;
            self.expect(&TokenKind::Assign)?;
            let expr = Box::new(self.parse_expr()?);
            return Ok(Stmt {
                kind: StmtKind::VarDecl { name, expr },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwIf) {
            let cond = Box::new(self.parse_expr()?);
            let then = self.parse_block()?;
            let else_branch = if self.eat(&TokenKind::KwElse) {
                Some(self.parse_block()?)
            } else {
                None
            };
            return Ok(Stmt {
                kind: StmtKind::If {
                    cond,
                    then,
                    else_branch,
                },
                span: sp,
            });
        }
        if self.eat(&TokenKind::KwWhile) {
            let cond = Box::new(self.parse_expr()?);
            let body = self.parse_block()?;
            return Ok(Stmt {
                kind: StmtKind::While { cond, body },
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
        // Assignment: ident = expr
        if let Some(t) = self.peek() {
            if let TokenKind::Ident(_) = &t.kind {
                if let Some(t2) = self.tokens.get(self.pos + 1) {
                    if t2.kind == TokenKind::Assign {
                        let (name, _) = self.expect_ident()?;
                        self.expect(&TokenKind::Assign)?;
                        let expr = Box::new(self.parse_expr()?);
                        return Ok(Stmt {
                            kind: StmtKind::Assign { name, expr },
                            span: sp,
                        });
                    }
                }
            }
        }
        let expr = Box::new(self.parse_expr()?);
        Ok(Stmt {
            kind: StmtKind::ExprStmt { expr },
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
                    | TokenKind::LParen
            )
        )
    }

    fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_binary(1)
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, Diagnostic> {
        let mut lhs = self.parse_unary()?;
        while let Some(t) = self.peek() {
            let (op, prec) = match &t.kind {
                TokenKind::Plus => (BinOp::Add, 2u8),
                TokenKind::Minus => (BinOp::Sub, 2),
                TokenKind::Star => (BinOp::Mul, 3),
                TokenKind::Slash => (BinOp::Div, 3),
                TokenKind::Percent => (BinOp::Rem, 3),
                TokenKind::EqEq => (BinOp::Eq, 1),
                TokenKind::NotEq => (BinOp::Ne, 1),
                TokenKind::Lt => (BinOp::Lt, 1),
                TokenKind::LtEq => (BinOp::Le, 1),
                TokenKind::Gt => (BinOp::Gt, 1),
                TokenKind::GtEq => (BinOp::Ge, 1),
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
                let operand = Box::new(self.parse_unary()?);
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand,
                    },
                })
            }
            Some(t) if t.kind == TokenKind::Not => {
                let sp = Span::new(t.line, t.col);
                self.advance();
                let operand = Box::new(self.parse_unary()?);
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
        while self.at(&TokenKind::LParen) {
            let sp = self.peek_span();
            self.advance(); // (
            let mut args = Vec::new();
            if !self.at(&TokenKind::RParen) {
                loop {
                    args.push(self.parse_expr()?);
                    if !self.eat(&TokenKind::Comma) {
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
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Expr {
                    span: sp,
                    kind: ExprKind::Var(name),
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

pub fn parse(tokens: &[Token]) -> Result<Program, Diagnostic> {
    let mut p = Parser { tokens, pos: 0 };
    p.parse_program()
}
