use lexer::lex;
use parser::*;

fn parse_src(src: &str) -> Program {
    let tokens = lex(src).expect("lex should succeed");
    parse(&tokens).expect("parse should succeed")
}

fn parse_err(src: &str) -> parser::Diagnostic {
    let tokens = lex(src).expect("lex should succeed");
    parse(&tokens).expect_err("parse should fail")
}

const HELLO: &str = r#"
fun add(a: int, b: int) -> int {
    return a + b
}

fun main() {
    let name = "Jojin"
    var total = add(2, 3)
    say("Hello, " + name)
    say(total)
}
"#;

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

    match &add.body[0].kind {
        StmtKind::Return { expr: Some(e) } => match &e.kind {
            ExprKind::Binary { op, lhs, rhs } => {
                assert_eq!(*op, BinOp::Add);
                match &lhs.kind {
                    ExprKind::Var(v) => assert_eq!(v, "a"),
                    other => panic!("unexpected lhs: {:?}", other),
                }
                match &rhs.kind {
                    ExprKind::Var(v) => assert_eq!(v, "b"),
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
    assert!(matches!(body[0].kind, StmtKind::Let { .. }));
    assert!(matches!(body[1].kind, StmtKind::VarDecl { .. }));
    assert!(matches!(body[2].kind, StmtKind::Assign { .. }));
    assert!(matches!(body[3].kind, StmtKind::If { .. }));
    assert!(matches!(body[4].kind, StmtKind::While { .. }));
    assert!(matches!(body[5].kind, StmtKind::Return { expr: None }));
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
    let program = parse_src("fun f() { return 1 + 2 * 3 - 4 }");
    let expr = match &program.functions[0].body[0].kind {
        StmtKind::Return { expr: Some(e) } => e.as_ref().clone(),
        other => panic!("expected return, got {:?}", other),
    };
    let ExprKind::Binary { op, lhs, rhs } = expr.kind else {
        panic!("expected binary");
    };
    assert_eq!(op, BinOp::Sub);
    assert!(matches!(rhs.kind, ExprKind::Int(4)));
    let ExprKind::Binary {
        op: add_op,
        lhs: a,
        rhs: mul,
    } = &lhs.kind
    else {
        panic!("expected add binary");
    };
    assert_eq!(*add_op, BinOp::Add);
    assert!(matches!(a.kind, ExprKind::Int(1)));
    let ExprKind::Binary {
        op: mul_op,
        lhs: l,
        rhs: r,
    } = &mul.kind
    else {
        panic!("expected mul binary");
    };
    assert_eq!(*mul_op, BinOp::Mul);
    assert!(matches!(l.kind, ExprKind::Int(2)));
    assert!(matches!(r.kind, ExprKind::Int(3)));
}

#[test]
fn diagnostic_has_position_for_missing_brace() {
    let d = parse_err("fun main() { let x = 1");
    assert_eq!(d.line, 1);
    assert!(d.message.contains("expected"));
}

#[test]
fn expr_carries_span() {
    let program = parse_src("fun main() { let x = 1 + 2 }");
    let stmt = &program.functions[0].body[0];
    assert_eq!(stmt.span.line, 1);
    match &stmt.kind {
        StmtKind::Let { expr, .. } => {
            // '+' is at column 22 (1-based) in that string
            assert_eq!(expr.span.line, 1);
            assert!(expr.span.col > 0);
        }
        _ => panic!("expected let"),
    }
}

#[test]
fn m2_parses_struct_def_and_literal() {
    let src = r#"
struct Point {
    x: int,
    y: int,
}

struct Team {
    members: [Point],
}

fun main() {
    let p = Point { x: 1, y: 2 }
    let t = Team { members: [p] }
    let xs: [int] = []
    say(t.members[0].x)
}
"#;
    let program = parse_src(src);
    assert_eq!(program.structs.len(), 2);
    assert_eq!(program.structs[0].name, "Point");
    assert_eq!(program.structs[0].fields.len(), 2);
    assert_eq!(program.structs[1].name, "Team");
    assert_eq!(
        program.structs[1].fields[0].ty,
        TypeName::Array(Box::new(TypeName::Named("Point".to_string())))
    );

    let body = &program.functions[0].body;
    assert_eq!(body.len(), 4);
    assert!(matches!(
        &body[0].kind,
        StmtKind::Let { expr, ty: None, .. }
            if matches!(&expr.kind, ExprKind::StructLit { name, fields } if name == "Point" && fields.len() == 2)
    ));
    assert!(matches!(
        &body[2].kind,
        StmtKind::Let { ty: Some(TypeName::Array(inner)), expr, .. }
            if **inner == TypeName::Int && matches!(&expr.kind, ExprKind::ArrayLit { elements } if elements.is_empty())
    ));
}

#[test]
fn m2_parses_chained_lvalue_assignment() {
    let program = parse_src(r#"fun main() { team.members[0].name = "Ada" }"#);
    let stmt = &program.functions[0].body[0];
    let StmtKind::AssignPath { target, expr } = &stmt.kind else {
        panic!("expected AssignPath, got {:?}", stmt.kind);
    };
    assert!(matches!(&expr.kind, ExprKind::Str(s) if s == "Ada"));
    let ExprKind::Field { object, name } = &target.kind else {
        panic!("expected Field target, got {:?}", target.kind);
    };
    assert_eq!(name, "name");
    let ExprKind::Index { object: arr, index } = &object.kind else {
        panic!("expected Index inside Field, got {:?}", object.kind);
    };
    assert!(matches!(&index.kind, ExprKind::Int(0)));
    assert!(matches!(&arr.kind, ExprKind::Field { name, .. } if name == "members"));
}

#[test]
fn m2_struct_literal_vs_block_in_if_while_for() {
    let src = r#"
fun main() {
    if x {
        say(1)
    } else {
        say(2)
    }
    while ok {
        say(3)
    }
    for item in items {
        say(item)
    }
    if (p == Point { x: 1, y: 2 }) {
        say(4)
    }
}
"#;
    let program = parse_src(src);
    let body = &program.functions[0].body;
    assert_eq!(body.len(), 4);
    assert!(matches!(
        &body[0].kind,
        StmtKind::If { cond, else_branch: Some(_), .. }
            if matches!(&cond.kind, ExprKind::Var(v) if v == "x")
    ));
    assert!(matches!(
        &body[1].kind,
        StmtKind::While { cond, .. }
            if matches!(&cond.kind, ExprKind::Var(v) if v == "ok")
    ));
    assert!(matches!(
        &body[2].kind,
        StmtKind::ForIn { var_name, iterable, .. }
            if var_name == "item" && matches!(&iterable.kind, ExprKind::Var(v) if v == "items")
    ));
    assert!(matches!(
        &body[3].kind,
        StmtKind::If { cond, .. }
            if matches!(&cond.kind, ExprKind::Binary { op: BinOp::Eq, rhs, .. }
                if matches!(&rhs.kind, ExprKind::StructLit { name, .. } if name == "Point"))
    ));
}

#[test]
fn m2_rejects_invalid_assignment_targets_and_broken_syntax() {
    assert!(parse_err("fun main() { f() = 1 }")
        .message
        .contains("invalid assignment target"));
    assert!(parse_err("fun main() { 1 + 2 = 3 }")
        .message
        .contains("invalid assignment target"));
    assert!(parse_err("struct Bad { x }").message.contains("expected"));
    assert!(parse_err("fun main() { let a = [1, 2 }")
        .message
        .contains("expected"));
    assert!(parse_err("fun main() { for x items { } }")
        .message
        .contains("expected"));
    assert!(parse_err("let x = 1")
        .message
        .contains("expected 'import', 'extern', 'fun', 'struct', or 'enum'"));
}

#[test]
fn m2_deep_nesting_returns_error_not_crash() {
    let n = 500;
    let deep_parens = format!(
        "fun main() {{ let x = {}1{} }}",
        "(".repeat(n),
        ")".repeat(n)
    );
    let d1 = parse_err(&deep_parens);
    assert!(d1.message.contains("too deep"), "got: {}", d1.message);

    let deep_blocks = format!(
        "fun main() {{ {}say(1){} }}",
        "if true { ".repeat(n),
        " }".repeat(n)
    );
    let d2 = parse_err(&deep_blocks);
    assert!(d2.message.contains("too deep"), "got: {}", d2.message);

    let deep_arrays = format!(
        "fun main() {{ let x: {}int{} = [] }}",
        "[".repeat(n),
        "]".repeat(n)
    );
    let d3 = parse_err(&deep_arrays);
    assert!(d3.message.contains("too deep"), "got: {}", d3.message);
}

#[test]
fn hundred_else_if_branches_parse_cleanly() {
    let mut src = String::from("fun main() {\n    let x = 50\n    if x == 0 { say(0) }");
    for i in 1..=100 {
        src.push_str(&format!(" else if x == {i} {{ say({i}) }}"));
    }
    src.push_str(" else { say(-1) }\n}\n");
    let prog = parse_src(&src);
    assert_eq!(prog.functions.len(), 1);
}

#[test]
fn parses_logical_and_or_precedence() {
    let prog = parse_src("fun main() { let r = a == 1 || b == 2 && c < 3 }");
    let stmt = &prog.functions[0].body[0];
    let StmtKind::Let { expr, .. } = &stmt.kind else {
        panic!("expected let");
    };
    let ExprKind::Binary { op, rhs, .. } = &expr.kind else {
        panic!("expected binary");
    };
    assert_eq!(*op, BinOp::Or);
    let ExprKind::Binary { op: rhs_op, .. } = &rhs.kind else {
        panic!("expected rhs binary");
    };
    assert_eq!(*rhs_op, BinOp::And);
}

#[test]
fn parses_extern_c_declarations_and_rejects_fallible() {
    let prog = parse_src(
        "extern \"C\" fun strlen(s: string) -> int\nextern \"C\" fun puts(s: string)\nfun main() {}\n",
    );
    assert_eq!(prog.extern_funs.len(), 2);
    assert_eq!(prog.extern_funs[0].name, "strlen");
    assert_eq!(prog.extern_funs[0].params.len(), 1);
    assert_eq!(prog.extern_funs[1].name, "puts");
    assert!(prog.extern_funs[1].ret.is_none());

    let err = parse_err("extern \"C\" fun bad() -> int !\nfun main() {}\n");
    assert!(
        err.message.contains("cannot be marked fallible"),
        "got: {}",
        err.message
    );
}

#[test]
fn parses_generic_function_type_params() {
    let prog = parse_src(
        "fun id[T](x: T) -> T { return x }\nfun first[A, B](a: A, b: B) -> A { return a }\nfun main() {}\n",
    );
    assert_eq!(prog.functions[0].type_params, vec!["T"]);
    assert_eq!(prog.functions[1].type_params, vec!["A", "B"]);

    assert!(parse_err("fun bad[](x: int) {}\nfun main() {}\n")
        .message
        .contains("cannot be empty"));
    assert!(
        parse_err("fun dup[T, T](x: T) -> T { return x }\nfun main() {}\n")
            .message
            .contains("duplicate type parameter")
    );
}
