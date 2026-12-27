use lexer::lex;
use parser::parse;
use types::check;

fn check_src(src: &str) -> Result<(), types::Diagnostic> {
    let tokens = lex(src).expect("lex");
    let program = parse(&tokens).expect("parse");
    check(&program)
}

#[test]
fn hello_typechecks() {
    let src = r#"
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
    assert!(check_src(src).is_ok());
}

#[test]
fn bad_assignment_to_immutable() {
    let src = "fun main() { let x = 1 x = 2 }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("immutable"));
    assert_eq!(err.line, 1);
    assert!(err.col > 1);
}

#[test]
fn bad_type_mismatch() {
    let src = "fun main() { let x = 1 + \"hi\" }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("operator '+'"));
    assert_eq!(err.line, 1);
    assert!(err.col > 1);
}

#[test]
fn bad_unknown_variable() {
    let src = "fun main() { say(x) }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("unknown variable"));
    assert_eq!(err.line, 1);
}

#[test]
fn bad_if_condition_not_bool() {
    let src = "fun main() { if (1) { say(1) } }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("bool"));
}

#[test]
fn bad_call_arity() {
    let src = "fun add(a: int, b: int) -> int { return a + b } fun main() { say(add(1)) }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("expects 2"));
}

#[test]
fn while_and_comparison() {
    let src = "fun main() { var i = 0 while (i < 3) { i = i + 1 } say(i) }";
    assert!(check_src(src).is_ok());
}

#[test]
fn return_type_mismatch_reports_span() {
    let src = "fun f() -> int { return \"nope\" } fun main() { }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("return type mismatch"));
    assert_eq!(err.line, 1);
    assert!(err.col > 1);
}

#[test]
fn unknown_function_reports_span() {
    let src = "fun main() { nope(1) }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("unknown function 'nope'"));
    assert_eq!(err.line, 1);
    assert!(err.col > 10);
}
