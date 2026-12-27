use logos::lex;
use parser::*;
use types::check;

fn check_src(src: &str) -> Result<(), Vec<types::Diagnostic>> {
    let tokens = lex(src).expect("lex should succeed");
    let program = parse(&tokens).expect("parse should succeed");
    check(&program)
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
fn checks_hello_example() {
    let result = check_src(HELLO);
    assert!(
        result.is_ok(),
        "hello.ks should type check: {:?}",
        result.err()
    );
}

#[test]
fn rejects_int_plus_string() {
    let src = "fun main() { let x = 1 let y = x + \"s\" }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_assign_string_to_int() {
    let src = "fun main() { let x = 1 x = \"s\" }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_assign_to_undeclared() {
    let src = "fun main() { y = 5 }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_non_bool_if_condition() {
    let src = "fun main() { if (1) { } }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_wrong_return_type() {
    let src = "fun f() -> int { return true }\nfun main() { }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_binding_void() {
    let src = "fun main() { let x = say(\"hi\") }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_duplicate_variable() {
    let src = "fun main() { let x = 1 let x = 2 }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn accepts_valid_control_flow() {
    let src = "\
fun main() {
    var i = 0
    while (i < 3) {
        i = i + 1
    }
    if (i == 3) { say(i) } else { say(0) }
    let f = 1.5 + 2.5
    let b = 1 < 2
}
";
    let result = check_src(src);
    assert!(result.is_ok(), "expected ok: {:?}", result.err());
}

#[test]
fn rejects_undefined_variable() {
    let src = "fun main() { let x = y + 1 }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_call_with_wrong_argument_type() {
    let src =
        "fun add(a: int, b: int) -> int { return a + b }\nfun main() { let x = add(1, \"s\") }";
    let result = check_src(src);
    assert!(result.is_err());
}

#[test]
fn rejects_missing_main() {
    let src = "fun f() -> int { return 1 }";
    let tokens = logos::lex(src).expect("lex");
    let program = parse(&tokens).expect("parse");
    let result = types::check(&program);
    assert!(result.is_err());
}
