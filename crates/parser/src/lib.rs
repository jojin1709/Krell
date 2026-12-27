//! Kestrel parser.
//!
//! Handwritten recursive descent parser with Pratt (precedence climbing)
//! expression parsing. Produces an AST of functions, statements and
//! expressions. Never panics: all errors are returned as `Diagnostic`.

use logos::Token;
use logos::TokenKind;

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
pub enum Expr {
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
pub enum Stmt {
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
    pub params: Vec<(String, TypeName)>,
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

    fn advance(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn at(&self, kind: &TokenKind) -> bool {
        match self.peek() {
            Some(t) => &t.kind == kind,
            None => false,
        }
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
        match self.peek() {
            Some(t) => Diagnostic {
                message: msg.to_string(),
                line: t.line,
                col: t.col,
                help: format!("Expected near '{}' (line {}, col {}).", msg, t.line, t.col),
            },
            None => Diagnostic {
                message: msg.to_string(),
                line: 1,
                col: 1,
                help: msg.to_string(),
            },
        }
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<(), Diagnostic> {
        if self.eat(kind) {
            Ok(())
        } else {
            Err(self.err_at(&format!("expected {}", kind_name(kind))))
        }
    }

    fn expect_ident(&mut self) -> Result<String, Diagnostic> {
        match self.peek() {
            Some(t) => match &t.kind {
                TokenKind::Ident(name) => {
                    let name = name.clone();
                    self.advance();
                    Ok(name)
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
        let name = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;
        let mut params: Vec<(String, TypeName)> = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                let pname = self.expect_ident()?;
                self.expect(&TokenKind::Colon)?;
                let ptype = self.expect_type()?;
                params.push((pname, ptype));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen)?;
        let mut ret: Option<TypeName> = None;
        if self.eat(&TokenKind::Arrow) {
            ret = Some(self.expect_type()?);
        }
        let body = self.parse_block()?;
        Ok(Function {
            name,
            params,
            ret,
            body,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            if self.at(&TokenKind::Eof) {
                return Err(self.err_at("expected '}' before end of file"));
            }
            stmts.push(self.parse_statement()?);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(stmts)
    }

    fn parse_statement(&mut self) -> Result<Stmt, Diagnostic> {
        if self.eat(&TokenKind::KwLet) {
            let name = self.expect_ident()?;
            self.expect(&TokenKind::Assign)?;
            let expr = self.parse_expr()?;
            return Ok(Stmt::Let {
                name,
                expr: Box::new(expr),
            });
        }
        if self.eat(&TokenKind::KwVar) {
            let name = self.expect_ident()?;
            self.expect(&TokenKind::Assign)?;
            let expr = self.parse_expr()?;
            return Ok(Stmt::VarDecl {
                name,
                expr: Box::new(expr),
            });
        }
        if self.eat(&TokenKind::Assign) {
            let name = self.expect_ident()?;
            let expr = self.parse_expr()?;
            return Ok(Stmt::Assign {
                name,
                expr: Box::new(expr),
            });
        }
        if self.eat(&TokenKind::KwIf) {
            self.expect(&TokenKind::LParen)?;
            let cond = self.parse_expr()?;
            self.expect(&TokenKind::RParen)?;
            let then = self.parse_block()?;
            let else_branch = if self.eat(&TokenKind::KwElse) {
                Some(self.parse_block()?)
            } else {
                None
            };
            return Ok(Stmt::If {
                cond: Box::new(cond),
                then,
                else_branch,
            });
        }
        if self.eat(&TokenKind::KwWhile) {
            self.expect(&TokenKind::LParen)?;
            let cond = self.parse_expr()?;
            self.expect(&TokenKind::RParen)?;
            let body = self.parse_block()?;
            return Ok(Stmt::While {
                cond: Box::new(cond),
                body,
            });
        }
        if self.eat(&TokenKind::KwReturn) {
            let expr = if self.starts_expression() {
                Some(self.parse_expr()?)
            } else {
                None
            };
            return Ok(Stmt::Return {
                expr: expr.map(Box::new),
            });
        }
        // Assignment statement: `name = expr`.
        if let Some(t) = self.peek() {
            if let TokenKind::Ident(_) = &t.kind {
                if let Some(t2) = self.tokens.get(self.pos + 1) {
                    if t2.kind == TokenKind::Assign {
                        let name = self.expect_ident()?;
                        self.expect(&TokenKind::Assign)?;
                        let expr = self.parse_expr()?;
                        return Ok(Stmt::Assign {
                            name,
                            expr: Box::new(expr),
                        });
                    }
                }
            }
        }
        // Otherwise: expression statement.
        let expr = self.parse_expr()?;
        Ok(Stmt::ExprStmt {
            expr: Box::new(expr),
        })
    }

    fn starts_expression(&self) -> bool {
        match self.peek() {
            Some(t) => matches!(
                &t.kind,
                TokenKind::Int(_)
                    | TokenKind::Float(_)
                    | TokenKind::Str(_)
                    | TokenKind::Ident(_)
                    | TokenKind::True
                    | TokenKind::False
                    | TokenKind::Minus
                    | TokenKind::Not
                    | TokenKind::LParen
            ),
            None => false,
        }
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
            self.advance();
            let rhs = self.parse_binary(prec + 1)?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        if self.eat(&TokenKind::Minus) {
            let operand = self.parse_unary()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Neg,
                operand: Box::new(operand),
            });
        }
        if self.eat(&TokenKind::Not) {
            let operand = self.parse_unary()?;
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                operand: Box::new(operand),
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&TokenKind::LParen) {
                let mut args: Vec<Expr> = Vec::new();
                if !self.at(&TokenKind::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RParen)?;
                expr = Expr::Call {
                    callee: Box::new(expr),
                    args,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, Diagnostic> {
        let t = match self.peek() {
            Some(t) => t.clone(),
            None => {
                return Err(self.err_at("expected an expression"));
            }
        };
        match t.kind {
            TokenKind::Int(v) => {
                self.advance();
                Ok(Expr::Int(v))
            }
            TokenKind::Float(v) => {
                self.advance();
                Ok(Expr::Float(v))
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(Expr::Str(s))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::Bool(true))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::Bool(false))
            }
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Expr::Var(name))
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(expr)
            }
            _ => Err(self.err_at("expected an expression")),
        }
    }
}

pub fn parse(tokens: &[Token]) -> Result<Program, Diagnostic> {
    let mut parser = Parser { tokens, pos: 0 };
    parser.parse_program()
}
