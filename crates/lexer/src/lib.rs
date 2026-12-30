//! Krell lexer.
//!
//! Tokenizes Krell source using the `logos` crate for lexing and then
//! attaches 1-based line/column spans. Lexical errors are returned as
//! `Diagnostic` values; the lexer never panics.

use logos::Logos;

#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(skip r"[ \t\r\n]+")]
#[logos(skip r"//[^\n]*")]
enum RawToken {
    #[token("fun")]
    KwFun,
    #[token("pub")]
    KwPub,
    #[token("let")]
    KwLet,
    #[token("var")]
    KwVar,
    #[token("if")]
    KwIf,
    #[token("else")]
    KwElse,
    #[token("while")]
    KwWhile,
    #[token("for")]
    KwFor,
    #[token("in")]
    KwIn,
    #[token("struct")]
    KwStruct,
    #[token("enum")]
    KwEnum,
    #[token("extern")]
    KwExtern,
    #[token("match")]
    KwMatch,
    #[token("return")]
    KwReturn,
    #[token("break")]
    KwBreak,
    #[token("continue")]
    KwContinue,
    #[token("fail")]
    KwFail,
    #[token("try")]
    KwTry,
    #[token("catch")]
    KwCatch,
    #[token("or")]
    KwOr,
    #[token("import")]
    KwImport,
    #[token("impl")]
    KwImpl,
    #[token("as")]
    KwAs,
    #[token("int")]
    TypeInt,
    #[token("float")]
    TypeFloat,
    #[token("bool")]
    TypeBool,
    #[token("string")]
    TypeString,
    #[token("true")]
    True,
    #[token("false")]
    False,

    #[token("->")]
    Arrow,
    #[token("=>")]
    FatArrow,
    #[token("==")]
    EqEq,
    #[token("!=")]
    NotEq,
    #[token("<=")]
    LtEq,
    #[token(">=")]
    GtEq,
    #[token("&&")]
    AndAnd,
    #[token("||")]
    OrOr,

    #[token("+")]
    Plus,
    #[token("-")]
    Minus,
    #[token("*")]
    Star,
    #[token("/")]
    Slash,
    #[token("%")]
    Percent,
    #[token("=")]
    Assign,
    #[token("<")]
    Lt,
    #[token(">")]
    Gt,
    #[token("!")]
    Not,
    #[token("(")]
    LParen,
    #[token(")")]
    RParen,
    #[token("{")]
    LBrace,
    #[token("}")]
    RBrace,
    #[token("[")]
    LBracket,
    #[token("]")]
    RBracket,
    #[token(".")]
    Dot,
    #[token(",")]
    Comma,
    #[token(":")]
    Colon,
    #[token("@")]
    At,

    #[regex(r"[0-9][0-9_]*(?:GB|MB|KB|B)", parse_size)]
    Size(u64),
    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*", parse_float)]
    Float(f64),
    #[regex(r"[0-9][0-9_]*", parse_int)]
    Int(i64),

    #[regex(r#""([^"\\\n]|\\.)*""#, parse_string)]
    Str(String),

    #[regex(r"[A-Za-z_][A-Za-z0-9_]*", |lex| lex.slice().to_string())]
    Ident(String),
}

fn parse_int(lex: &mut logos::Lexer<RawToken>) -> Option<i64> {
    let cleaned: String = lex.slice().chars().filter(|&c| c != '_').collect();
    cleaned.parse::<i64>().ok()
}

fn parse_float(lex: &mut logos::Lexer<RawToken>) -> Option<f64> {
    let cleaned: String = lex.slice().chars().filter(|&c| c != '_').collect();
    cleaned.parse::<f64>().ok()
}

fn parse_size(lex: &mut logos::Lexer<RawToken>) -> Option<u64> {
    let s = lex.slice();
    let (digits, mult) = if let Some(d) = s.strip_suffix("GB") {
        (d, 1024u64 * 1024 * 1024)
    } else if let Some(d) = s.strip_suffix("MB") {
        (d, 1024u64 * 1024)
    } else if let Some(d) = s.strip_suffix("KB") {
        (d, 1024u64)
    } else {
        let d = s.strip_suffix('B')?;
        (d, 1u64)
    };
    let cleaned: String = digits.chars().filter(|&c| c != '_').collect();
    let n = cleaned.parse::<u64>().ok()?;
    n.checked_mul(mult)
}

fn parse_string(lex: &mut logos::Lexer<RawToken>) -> Option<String> {
    let s = lex.slice();
    // strip surrounding quotes
    let inner = &s[1..s.len() - 1];
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                _ => return None,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Int(i64),
    Size(u64),
    Float(f64),
    Str(String),
    Ident(String),
    KwFun,
    KwPub,
    KwLet,
    KwVar,
    KwIf,
    KwElse,
    KwWhile,
    KwFor,
    KwIn,
    KwStruct,
    KwEnum,
    KwExtern,
    KwMatch,
    KwReturn,
    KwBreak,
    KwContinue,
    KwFail,
    KwTry,
    KwCatch,
    KwOr,
    KwImport,
    KwImpl,
    KwAs,
    TypeInt,
    TypeFloat,
    TypeBool,
    TypeString,
    True,
    False,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Assign,
    Arrow,
    FatArrow,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Not,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Dot,
    Comma,
    Colon,
    At,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub message: String,
    pub line: usize,
    pub col: usize,
    pub help: String,
}

fn line_col(input: &str, offset: usize) -> (usize, usize) {
    let before = &input[..offset.min(input.len())];
    let line = before.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1;
    let col = before
        .rsplit('\n')
        .next()
        .map(|s| s.chars().count() + 1)
        .unwrap_or(1);
    (line, col)
}

fn to_kind(raw: RawToken) -> TokenKind {
    match raw {
        RawToken::KwFun => TokenKind::KwFun,
        RawToken::KwPub => TokenKind::KwPub,
        RawToken::KwLet => TokenKind::KwLet,
        RawToken::KwVar => TokenKind::KwVar,
        RawToken::KwIf => TokenKind::KwIf,
        RawToken::KwElse => TokenKind::KwElse,
        RawToken::KwWhile => TokenKind::KwWhile,
        RawToken::KwFor => TokenKind::KwFor,
        RawToken::KwIn => TokenKind::KwIn,
        RawToken::KwStruct => TokenKind::KwStruct,
        RawToken::KwEnum => TokenKind::KwEnum,
        RawToken::KwExtern => TokenKind::KwExtern,
        RawToken::KwMatch => TokenKind::KwMatch,
        RawToken::KwReturn => TokenKind::KwReturn,
        RawToken::KwBreak => TokenKind::KwBreak,
        RawToken::KwContinue => TokenKind::KwContinue,
        RawToken::KwFail => TokenKind::KwFail,
        RawToken::KwTry => TokenKind::KwTry,
        RawToken::KwCatch => TokenKind::KwCatch,
        RawToken::KwOr => TokenKind::KwOr,
        RawToken::KwImport => TokenKind::KwImport,
        RawToken::KwImpl => TokenKind::KwImpl,
        RawToken::KwAs => TokenKind::KwAs,
        RawToken::TypeInt => TokenKind::TypeInt,
        RawToken::TypeFloat => TokenKind::TypeFloat,
        RawToken::TypeBool => TokenKind::TypeBool,
        RawToken::TypeString => TokenKind::TypeString,
        RawToken::True => TokenKind::True,
        RawToken::False => TokenKind::False,
        RawToken::Arrow => TokenKind::Arrow,
        RawToken::FatArrow => TokenKind::FatArrow,
        RawToken::EqEq => TokenKind::EqEq,
        RawToken::NotEq => TokenKind::NotEq,
        RawToken::LtEq => TokenKind::LtEq,
        RawToken::GtEq => TokenKind::GtEq,
        RawToken::AndAnd => TokenKind::AndAnd,
        RawToken::OrOr => TokenKind::OrOr,
        RawToken::Plus => TokenKind::Plus,
        RawToken::Minus => TokenKind::Minus,
        RawToken::Star => TokenKind::Star,
        RawToken::Slash => TokenKind::Slash,
        RawToken::Percent => TokenKind::Percent,
        RawToken::Assign => TokenKind::Assign,
        RawToken::Lt => TokenKind::Lt,
        RawToken::Gt => TokenKind::Gt,
        RawToken::Not => TokenKind::Not,
        RawToken::LParen => TokenKind::LParen,
        RawToken::RParen => TokenKind::RParen,
        RawToken::LBrace => TokenKind::LBrace,
        RawToken::RBrace => TokenKind::RBrace,
        RawToken::LBracket => TokenKind::LBracket,
        RawToken::RBracket => TokenKind::RBracket,
        RawToken::Dot => TokenKind::Dot,
        RawToken::Comma => TokenKind::Comma,
        RawToken::Colon => TokenKind::Colon,
        RawToken::At => TokenKind::At,
        RawToken::Size(v) => TokenKind::Size(v),
        RawToken::Float(v) => TokenKind::Float(v),
        RawToken::Int(v) => TokenKind::Int(v),
        RawToken::Str(s) => TokenKind::Str(s),
        RawToken::Ident(s) => TokenKind::Ident(s),
    }
}

/// Expand an `f"..."` interpolated string into `("literal" + str(expr) + ...)` tokens.
fn lex_fstring(input: &str, start: usize, out: &mut Vec<Token>) -> Result<usize, Diagnostic> {
    let (base_line, base_col) = line_col(input, start);
    let bytes = input.as_bytes();
    let mut i = start + 2; // skip `f"`
    let mut lit = String::new();
    let mut parts: Vec<Result<String, (String, usize, usize)>> = Vec::new();
    let mut closed = false;

    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap_or('\0');
        match ch {
            '"' => {
                if !lit.is_empty() {
                    parts.push(Ok(std::mem::take(&mut lit)));
                }
                i += 1;
                closed = true;
                break;
            }
            '\n' => {
                return Err(Diagnostic {
                    message: "unterminated f-string literal".to_string(),
                    line: base_line,
                    col: base_col,
                    help: "Add a closing \" to end the f-string.".to_string(),
                });
            }
            '\\' => {
                i += 1;
                let esc = input[i..].chars().next().ok_or_else(|| Diagnostic {
                    message: "unterminated escape in f-string".to_string(),
                    line: base_line,
                    col: base_col,
                    help: "Finish the escape sequence and close the f-string.".to_string(),
                })?;
                match esc {
                    '"' => lit.push('"'),
                    '\\' => lit.push('\\'),
                    'n' => lit.push('\n'),
                    't' => lit.push('\t'),
                    'r' => lit.push('\r'),
                    other => {
                        let (l, c) = line_col(input, i);
                        return Err(Diagnostic {
                            message: format!("unknown escape '\\{other}' in f-string"),
                            line: l,
                            col: c,
                            help: "Use \\\", \\\\, \\n, \\t, or \\r.".to_string(),
                        });
                    }
                }
                i += esc.len_utf8();
            }
            '{' => {
                if input[i + 1..].starts_with('{') {
                    lit.push('{');
                    i += 2;
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(Ok(std::mem::take(&mut lit)));
                }
                let expr_start = i + 1;
                let (el, ec) = line_col(input, i);
                i += 1;
                let mut depth = 1usize;
                let mut in_str = false;
                while i < bytes.len() && depth > 0 {
                    let c = input[i..].chars().next().unwrap_or('\0');
                    if in_str {
                        if c == '\\' {
                            i += 1;
                            if let Some(next_c) = input[i..].chars().next() {
                                i += next_c.len_utf8();
                            }
                            continue;
                        }
                        if c == '"' {
                            in_str = false;
                        }
                    } else {
                        match c {
                            '"' => in_str = true,
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            _ => {}
                        }
                    }
                    if depth > 0 {
                        i += c.len_utf8();
                    }
                }
                if depth != 0 {
                    return Err(Diagnostic {
                        message: "unclosed '{' in f-string".to_string(),
                        line: el,
                        col: ec,
                        help: "Add a matching '}' or escape it as '{{'.".to_string(),
                    });
                }
                let expr_src = input[expr_start..i].trim().to_string();
                if expr_src.is_empty() {
                    return Err(Diagnostic {
                        message: "empty '{}' expression in f-string".to_string(),
                        line: el,
                        col: ec,
                        help: "Put an expression inside {...}, e.g. f\"hi {name}\".".to_string(),
                    });
                }
                parts.push(Err((expr_src, el, ec)));
                i += 1; // skip '}'
            }
            '}' => {
                if input[i + 1..].starts_with('}') {
                    lit.push('}');
                    i += 2;
                    continue;
                }
                let (l, c) = line_col(input, i);
                return Err(Diagnostic {
                    message: "unmatched '}' in f-string".to_string(),
                    line: l,
                    col: c,
                    help: "Escape a literal brace as '}}'.".to_string(),
                });
            }
            other => {
                lit.push(other);
                i += other.len_utf8();
            }
        }
    }

    if !closed {
        return Err(Diagnostic {
            message: "unterminated f-string literal".to_string(),
            line: base_line,
            col: base_col,
            help: "Add a closing \" to end the f-string.".to_string(),
        });
    }

    if parts.is_empty() {
        out.push(Token {
            kind: TokenKind::Str(String::new()),
            line: base_line,
            col: base_col,
        });
        return Ok(i);
    }

    out.push(Token {
        kind: TokenKind::LParen,
        line: base_line,
        col: base_col,
    });
    for (idx, part) in parts.into_iter().enumerate() {
        if idx > 0 {
            out.push(Token {
                kind: TokenKind::Plus,
                line: base_line,
                col: base_col,
            });
        }
        match part {
            Ok(s) => out.push(Token {
                kind: TokenKind::Str(s),
                line: base_line,
                col: base_col,
            }),
            Err((expr_src, el, ec)) => {
                let mut inner = lex(&expr_src)?;
                if matches!(inner.last().map(|t| &t.kind), Some(TokenKind::Eof)) {
                    inner.pop();
                }
                out.push(Token {
                    kind: TokenKind::Ident("str".to_string()),
                    line: el,
                    col: ec,
                });
                out.push(Token {
                    kind: TokenKind::LParen,
                    line: el,
                    col: ec,
                });
                for mut tok in inner {
                    tok.line = el;
                    tok.col = ec;
                    out.push(tok);
                }
                out.push(Token {
                    kind: TokenKind::RParen,
                    line: el,
                    col: ec,
                });
            }
        }
    }
    out.push(Token {
        kind: TokenKind::RParen,
        line: base_line,
        col: base_col,
    });

    Ok(i)
}

/// Lex a Krell source file into tokens. The returned vector always ends
/// with an `Eof` token. On lexical errors, returns `Err` with position info.
pub fn lex(input: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut tokens = Vec::new();
    let mut offset = 0usize;

    while offset < input.len() {
        // Skip block comments manually (logos regex engine can be picky here).
        if input[offset..].starts_with("/*") {
            let (line, col) = line_col(input, offset);
            match input[offset + 2..].find("*/") {
                Some(end) => {
                    offset = offset + 2 + end + 2;
                    continue;
                }
                None => {
                    return Err(Diagnostic {
                        message: "unterminated block comment".to_string(),
                        line,
                        col,
                        help: "Add '*/' to close the comment.".to_string(),
                    });
                }
            }
        }

        // Skip leading whitespace before checking for `f"..."` strings.
        if let Some(ch) = input[offset..].chars().next() {
            if matches!(ch, ' ' | '\t' | '\r' | '\n') {
                offset += ch.len_utf8();
                continue;
            }
        }

        if input[offset..].starts_with("f\"") {
            offset = lex_fstring(input, offset, &mut tokens)?;
            continue;
        }

        let mut lexer = RawToken::lexer(&input[offset..]);
        match lexer.next() {
            Some(Ok(raw)) => {
                let span = lexer.span();
                // Handle block comments that logos may split into '/' and '*'
                if matches!(raw, RawToken::Slash) && input[offset + span.end..].starts_with('*') {
                    let (line, col) = line_col(input, offset + span.start);
                    let comment_start = offset + span.start;
                    match input[comment_start + 2..].find("*/") {
                        Some(end) => {
                            offset = comment_start + 2 + end + 2;
                            continue;
                        }
                        None => {
                            return Err(Diagnostic {
                                message: "unterminated block comment".to_string(),
                                line,
                                col,
                                help: "Add '*/' to close the comment.".to_string(),
                            });
                        }
                    }
                }
                let (line, col) = line_col(input, offset + span.start);
                tokens.push(Token {
                    kind: to_kind(raw),
                    line,
                    col,
                });
                offset += span.end;
            }
            Some(Err(())) => {
                let span = lexer.span();
                let (line, col) = line_col(input, offset + span.start);
                let slice = &input[offset + span.start..offset + span.end];
                if slice.starts_with("/*") {
                    // should have been handled above, but be safe
                    continue;
                }
                let message = if slice.starts_with('"') {
                    "unterminated string literal".to_string()
                } else {
                    format!(
                        "unexpected character '{}'",
                        slice.chars().next().unwrap_or('?')
                    )
                };
                let help = if slice.starts_with('"') {
                    "Add a closing \" to end the string.".to_string()
                } else {
                    "Remove this character or fix the typo.".to_string()
                };
                return Err(Diagnostic {
                    message,
                    line,
                    col,
                    help,
                });
            }
            None => break,
        }
    }

    let (line, col) = line_col(input, input.len());
    tokens.push(Token {
        kind: TokenKind::Eof,
        line,
        col,
    });
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let tokens = lex(src).expect("lex should succeed");
        tokens.into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn lexes_keywords() {
        assert_eq!(
            kinds("let var if else while return fun int float bool string true false"),
            vec![
                TokenKind::KwLet,
                TokenKind::KwVar,
                TokenKind::KwIf,
                TokenKind::KwElse,
                TokenKind::KwWhile,
                TokenKind::KwReturn,
                TokenKind::KwFun,
                TokenKind::TypeInt,
                TokenKind::TypeFloat,
                TokenKind::TypeBool,
                TokenKind::TypeString,
                TokenKind::True,
                TokenKind::False,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_numbers_operators_and_identifiers() {
        assert_eq!(
            kinds("let x = 42 + 3.5 * 2 - -1"),
            vec![
                TokenKind::KwLet,
                TokenKind::Ident("x".to_string()),
                TokenKind::Assign,
                TokenKind::Int(42),
                TokenKind::Plus,
                TokenKind::Float(3.5),
                TokenKind::Star,
                TokenKind::Int(2),
                TokenKind::Minus,
                TokenKind::Minus,
                TokenKind::Int(1),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_string_with_escapes() {
        let tokens = lex(r#""a\"b\\c\nd\te""#).unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Str("a\"b\\c\nd\te".to_string()));
    }

    #[test]
    fn skips_comments() {
        let tokens = lex("// line comment\n/* block\n comment */ let x = 1").unwrap();
        assert_eq!(tokens[0].kind, TokenKind::KwLet);
        assert_eq!(tokens[1].kind, TokenKind::Ident("x".to_string()));
    }

    #[test]
    fn lexes_logical_and_or() {
        assert_eq!(
            kinds("a && b || !c"),
            vec![
                TokenKind::Ident("a".to_string()),
                TokenKind::AndAnd,
                TokenKind::Ident("b".to_string()),
                TokenKind::OrOr,
                TokenKind::Not,
                TokenKind::Ident("c".to_string()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn unterminated_string_is_error() {
        let err = lex("\"abc").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("unterminated"));
    }

    #[test]
    fn bad_character_is_error() {
        let err = lex("let x = ~").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("unexpected character"));
    }

    #[test]
    fn m5_lexes_annotations_underscores_and_sizes() {
        assert_eq!(
            kinds("@limit(memory: 64MB, steps: 1_000_000)"),
            vec![
                TokenKind::At,
                TokenKind::Ident("limit".to_string()),
                TokenKind::LParen,
                TokenKind::Ident("memory".to_string()),
                TokenKind::Colon,
                TokenKind::Size(64 * 1024 * 1024),
                TokenKind::Comma,
                TokenKind::Ident("steps".to_string()),
                TokenKind::Colon,
                TokenKind::Int(1_000_000),
                TokenKind::RParen,
                TokenKind::Eof,
            ]
        );
        assert_eq!(
            kinds("16B 2KB 4MB 1GB"),
            vec![
                TokenKind::Size(16),
                TokenKind::Size(2048),
                TokenKind::Size(4 * 1024 * 1024),
                TokenKind::Size(1024 * 1024 * 1024),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn arrow_and_comparison_operators() {
        let tokens = lex("a -> b == c != d <= e >= f < g > h ! i").unwrap();
        let kinds: Vec<TokenKind> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert!(kinds.contains(&TokenKind::Arrow));
        assert!(kinds.contains(&TokenKind::EqEq));
        assert!(kinds.contains(&TokenKind::NotEq));
        assert!(kinds.contains(&TokenKind::LtEq));
        assert!(kinds.contains(&TokenKind::GtEq));
        assert!(kinds.contains(&TokenKind::Lt));
        assert!(kinds.contains(&TokenKind::Gt));
        assert!(kinds.contains(&TokenKind::Not));
    }

    #[test]
    fn m2_struct_array_and_for_in_tokens() {
        let src = "struct Point { x: int } for p in xs[0].items";
        let tokens = lex(src).expect("lex should succeed");
        let got: Vec<TokenKind> = tokens.into_iter().map(|t| t.kind).collect();
        assert_eq!(
            got,
            vec![
                TokenKind::KwStruct,
                TokenKind::Ident("Point".to_string()),
                TokenKind::LBrace,
                TokenKind::Ident("x".to_string()),
                TokenKind::Colon,
                TokenKind::TypeInt,
                TokenKind::RBrace,
                TokenKind::KwFor,
                TokenKind::Ident("p".to_string()),
                TokenKind::KwIn,
                TokenKind::Ident("xs".to_string()),
                TokenKind::LBracket,
                TokenKind::Int(0),
                TokenKind::RBracket,
                TokenKind::Dot,
                TokenKind::Ident("items".to_string()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn m2_keywords_do_not_split_identifiers() {
        assert_eq!(
            kinds("format inner struct_name"),
            vec![
                TokenKind::Ident("format".to_string()),
                TokenKind::Ident("inner".to_string()),
                TokenKind::Ident("struct_name".to_string()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn fstring_lexes_and_reports_errors() {
        let got = kinds(r#"f"hi {name}, {1 + 2} {{ok}}""#);
        assert_eq!(got.first(), Some(&TokenKind::LParen));
        assert!(got.contains(&TokenKind::Str("hi ".to_string())));
        assert!(got.contains(&TokenKind::Ident("str".to_string())));
        assert!(got.contains(&TokenKind::Ident("name".to_string())));
        assert!(got.contains(&TokenKind::Str(" {ok}".to_string())));

        assert_eq!(
            kinds(r#"f"""#),
            vec![TokenKind::Str(String::new()), TokenKind::Eof]
        );
        assert!(lex(r#"f"bad {}""#).is_err());
        assert!(lex(r#"f"bad {x""#).is_err());
        assert!(lex(r#"f"bad }""#).is_err());
    }
}
