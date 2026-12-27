use logos::lex;
use parser::*;

fn parse_src(src: &str) -> Program {
    let tokens = lex(src).expect("lex should succeed");
    parse(&tokens).expect("parse should succeed")
}

fn parse_err(src: &str) -> parser::Diagnostic {
    let tokens = lex(src).expect("lex should succeed");
    parse(&tokens).expect_err("parse should fail")
}

const HELLO: &str = "\
fun add(a: int, b: int) -> int {
    return a + b
}

fun main() {
    let name = \"Jojin\"
    var total = add(2, 3)
    say(\"Hello, \" + name)
    say(total)
}
";

#[test]
fn parses_hello_example() {
    let program = parse_src(HELLO);
    assert_eq!(program.functions.len(), 2);

    let add = &program.functions[0];
    assert_eq!(add.name, "add");
    assert_eq!(add.params.len(), 2);
    assert_eq!(add.params[0].0, "a");
    assert_eq!(add.params[0].1, TypeName::Int);
    assert_eq!(add.params[1].0, "b");
    assert_eq!(add.params[1].1, TypeName::Int);
    assert_eq!(add.ret, Some(TypeName::Int));

    match &add.body[0] {
        Stmt::Return { expr: Some(e) } => match e.as_ref() {
            Expr::Binary { op, lhs, rhs } => {
                assert_eq!(*op, BinOp::Add);
                match lhs.as_ref() {
                    Expr::Var(v) => assert_eq!(v, "a"),
                    other => panic!("unexpected lhs: {:?}", other),
                }
                match rhs.as_ref() {
                    Expr::Var(v) => assert_eq!(v, "b"),
                    other => panic!("unexpected rhs: {:?}", other),
                }
            }
            other => panic!("unexpected return expr: {:?}", other),
        },
        other => panic!("expected return, got {:?}", other),
    }
}

#[test]
fn parses_statements() {
    let program = parse_src(
        "fun main() {\n\
         let x = 1\n\
         var y = x + 2\n\
         y = y * 3\n\
         if (x > 1) { say(x) } else { say(0) }\n\
         while (x < 10) { x = x + 1 }\n\
         return\n\
        }\n",
    );
    let body = &program.functions[0].body;
    assert_eq!(body.len(), 6);
    assert!(matches!(body[0], Stmt::Let { .. }));
    assert!(matches!(body[1], Stmt::VarDecl { .. }));
    assert!(matches!(body[2], Stmt::Assign { .. }));
    assert!(matches!(body[3], Stmt::If { .. }));
    assert!(matches!(body[4], Stmt::While { .. }));
    assert!(matches!(body[5], Stmt::Return { expr: None }));
}

#[test]
fn broken_missing_brace_is_error() {
    let tokens = lex("fun main() { let x = 1").expect("lex");
    assert!(parse(&tokens).is_err());
}

#[test]
fn broken_missing_param_type_is_error() {
    let tokens = lex("fun main(a) { }").expect("lex");
    assert!(parse(&tokens).is_err());
}

#[test]
fn broken_missing_equals_is_error() {
    let tokens = lex("let x 5").expect("lex");
    assert!(parse(&tokens).is_err());
}

#[test]
fn parses_operator_precedence() {
    // 1 + 2 * 3 - 4  parses as  (1 + (2 * 3)) - 4
    let program = parse_src("fun f() { return 1 + 2 * 3 - 4 }");
    let expr = match &program.functions[0].body[0] {
        Stmt::Return { expr: Some(e) } => e.as_ref().clone(),
        other => panic!("expected return, got {:?}", other),
    };
    let Expr::Binary { op, lhs, rhs } = expr else {
        panic!("expected binary");
    };
    assert_eq!(op, BinOp::Sub);
    assert!(matches!(rhs.as_ref(), Expr::Int(4)));
    let Expr::Binary {
        op: add_op,
        lhs: a,
        rhs: mul,
    } = lhs.as_ref()
    else {
        panic!("expected add binary");
    };
    assert_eq!(*add_op, BinOp::Add);
    assert!(matches!(a.as_ref(), Expr::Int(1)));
    let Expr::Binary {
        op: mul_op,
        lhs: l,
        rhs: r,
    } = mul.as_ref()
    else {
        panic!("expected mul binary");
    };
    assert_eq!(*mul_op, BinOp::Mul);
    assert!(matches!(l.as_ref(), Expr::Int(2)));
    assert!(matches!(r.as_ref(), Expr::Int(3)));
}

#[test]
fn diagnostic_has_position_for_missing_brace() {
    let d = parse_err("fun main() { let x = 1");
    assert_eq!(d.line, 1);
    assert!(d.message.contains("expected"));
}
