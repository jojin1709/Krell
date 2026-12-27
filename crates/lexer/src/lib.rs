//! Kestrel lexer (logos).
//!
//! Turns Kestrel source text into a flat token stream. Every token records
//! the 1-based line and column of its first character. Lexical errors are
//! returned as `Diagnostic` values; the lexer never panics.

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Int(i64),
    Float(f64),
    Str(String),
    Ident(String),
    KwFun,
    KwLet,
    KwVar,
    KwIf,
    KwElse,
    KwWhile,
    KwReturn,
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
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Not,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Colon,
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

fn locate(input: &str, offset: usize) -> (usize, usize) {
    let before = &input[..offset.min(input.len())];
    let line = before.matches('\n').count() + 1;
    let col = offset - before.rfind('\n').map(|p| p + 1).unwrap_or(0) + 1;
    (line, col)
}

fn keyword_or_ident(text: &str) -> TokenKind {
    match text {
        "fun" => TokenKind::KwFun,
        "let" => TokenKind::KwLet,
        "var" => TokenKind::KwVar,
        "if" => TokenKind::KwIf,
        "else" => TokenKind::KwElse,
        "while" => TokenKind::KwWhile,
        "return" => TokenKind::KwReturn,
        "int" => TokenKind::TypeInt,
        "float" => TokenKind::TypeFloat,
        "bool" => TokenKind::TypeBool,
        "string" => TokenKind::TypeString,
        "true" => TokenKind::True,
        "false" => TokenKind::False,
        _ => TokenKind::Ident(text.to_string()),
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Lex a Kestrel source file into tokens. The returned vector always ends
/// with an `Eof` token. On lexical errors, returns `Err` with position info.
pub fn lex(input: &str) -> Result<Vec<Token>, Diagnostic> {
    let chars: Vec<char> = input.chars().collect();
    let n = chars.len();
    let mut tokens: Vec<Token> = Vec::new();
    let mut i = 0usize;

    macro_rules! err {
        ($msg:expr, $offset:expr) => {{
            let (line, col) = locate(input, $offset);
            return Err(Diagnostic {
                message: $msg.to_string(),
                line,
                col,
                help: "Fix the syntax error at this position.".to_string(),
            });
        }};
    }

    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < n && chars[i + 1] == '/' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < n && chars[i + 1] == '*' {
            let start = i;
            i += 2;
            let mut closed = false;
            while i < n {
                if chars[i] == '*' && i + 1 < n && chars[i + 1] == '/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                err!("unterminated block comment", start);
            }
            continue;
        }
        if is_ident_start(c) {
            let start = i;
            while i < n && is_ident_continue(chars[i]) {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let kind = keyword_or_ident(&text);
            let (line, col) = locate(input, start);
            tokens.push(Token { kind, line, col });
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < n && chars[i].is_ascii_digit() {
                i += 1;
            }
            let mut is_float = false;
            if i + 1 < n && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                while i < n && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let text: String = chars[start..i].iter().collect();
            let kind = if is_float {
                match text.parse::<f64>() {
                    Ok(v) => TokenKind::Float(v),
                    Err(_) => err!("invalid float literal '{}'", start),
                }
            } else {
                match text.parse::<i64>() {
                    Ok(v) => TokenKind::Int(v),
                    Err(_) => err!("integer literal '{}' out of range", start),
                }
            };
            let (line, col) = locate(input, start);
            tokens.push(Token { kind, line, col });
            continue;
        }
        if c == '"' {
            let start = i;
            i += 1;
            let mut value = String::new();
            let mut closed = false;
            while i < n {
                let ch = chars[i];
                if ch == '"' {
                    i += 1;
                    closed = true;
                    break;
                }
                if ch == '\n' {
                    break;
                }
                if ch == '\\' {
                    if i + 1 >= n {
                        break;
                    }
                    match chars[i + 1] {
                        '"' => {
                            value.push('"');
                            i += 2;
                        }
                        '\\' => {
                            value.push('\\');
                            i += 2;
                        }
                        'n' => {
                            value.push('\n');
                            i += 2;
                        }
                        't' => {
                            value.push('\t');
                            i += 2;
                        }
                        'r' => {
                            value.push('\r');
                            i += 2;
                        }
                        _ => {
                            err!("invalid escape '\\{}'", start);
                        }
                    }
                    continue;
                }
                value.push(ch);
                i += 1;
            }
            if !closed {
                err!("unterminated string literal", start);
            }
            let (line, col) = locate(input, start);
            tokens.push(Token {
                kind: TokenKind::Str(value),
                line,
                col,
            });
            continue;
        }
        // Multi-character operators first.
        if i + 1 < n {
            let two = chars[i..i + 2].iter().collect::<String>();
            match two.as_str() {
                "->" => {
                    let (line, col) = locate(input, i);
                    tokens.push(Token {
                        kind: TokenKind::Arrow,
                        line,
                        col,
                    });
                    i += 2;
                    continue;
                }
                "==" => {
                    let (line, col) = locate(input, i);
                    tokens.push(Token {
                        kind: TokenKind::EqEq,
                        line,
                        col,
                    });
                    i += 2;
                    continue;
                }
                "!=" => {
                    let (line, col) = locate(input, i);
                    tokens.push(Token {
                        kind: TokenKind::NotEq,
                        line,
                        col,
                    });
                    i += 2;
                    continue;
                }
                "<=" => {
                    let (line, col) = locate(input, i);
                    tokens.push(Token {
                        kind: TokenKind::LtEq,
                        line,
                        col,
                    });
                    i += 2;
                    continue;
                }
                ">=" => {
                    let (line, col) = locate(input, i);
                    tokens.push(Token {
                        kind: TokenKind::GtEq,
                        line,
                        col,
                    });
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        let (line, col) = locate(input, i);
        let kind = match c {
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            ',' => TokenKind::Comma,
            ':' => TokenKind::Colon,
            '+' => TokenKind::Plus,
            '-' => TokenKind::Minus,
            '*' => TokenKind::Star,
            '/' => TokenKind::Slash,
            '%' => TokenKind::Percent,
            '=' => TokenKind::Assign,
            '<' => TokenKind::Lt,
            '>' => TokenKind::Gt,
            '!' => TokenKind::Not,
            _ => {
                err!("unexpected character '{}'", i);
            }
        };
        tokens.push(Token { kind, line, col });
        i += 1;
    }

    let (line, col) = locate(input, n);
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
        assert_eq!(
            tokens[0].kind,
            TokenKind::Str("a\"b\\c\nd\te".to_string())
        );
    }

    #[test]
    fn skips_comments() {
        let tokens = lex("// line comment\n/* block\n comment */ let x = 1").unwrap();
        assert_eq!(tokens[0].kind, TokenKind::KwLet);
        assert_eq!(tokens[1].kind, TokenKind::Ident("x".to_string()));
    }

    #[test]
    fn unterminated_string_is_error() {
        let err = lex("\"abc").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("unterminated"));
    }

    #[test]
    fn bad_character_is_error() {
        let err = lex("let x = @").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("unexpected character"));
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
}
